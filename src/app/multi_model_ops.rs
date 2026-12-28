use std::sync::Arc;

use dbx_core::agent_kv::{KvDeleteOptions, KvPutOptions, KvValue, KvValueEncoding};
use dbx_core::connection::AppState;
use dbx_core::consul::{consul_delete_core, consul_get_core, consul_list_prefix_core, consul_put_core};
use dbx_core::document_ops::{
    CollectionInfo, DocumentDeleteId, delete_document_core_with_type, find_documents_core,
    find_documents_core_with_total, insert_document_core, list_collections_core, update_document_core,
};
use dbx_core::mongo_ops::{
    mongo_aggregate_documents_core, mongo_collection_stats_core, mongo_create_index_core, mongo_drop_indexes_core,
    mongo_list_index_specs_core,
};
use dbx_core::mq::service::{mq_list_topics_core, mq_test_connection_core};
use dbx_core::mq::types::{ListTopicsOpts, MqClusterInfo, NamespaceRef, TopicInfo};
use dbx_core::redis_ops::{
    redis_delete_key_in_db_core, redis_execute_command_core, redis_get_ttl_in_db_core, redis_get_value_in_db_core,
    redis_hash_del_in_db_core, redis_hash_set_in_db_core, redis_json_set_in_db_core, redis_list_databases_core,
    redis_list_push_in_db_core, redis_list_remove_in_db_core, redis_list_set_in_db_core, redis_rename_key_in_db_core,
    redis_scan_keys_batch_core, redis_set_add_in_db_core, redis_set_remove_in_db_core, redis_set_string_in_db_core,
    redis_set_ttl_in_db_core, redis_slowlog_get_core, redis_stream_add_in_db_core, redis_zadd_in_db_core,
    redis_zrem_in_db_core,
};
use dbx_drivers::db::document_result::DocumentQueryResult;
use dbx_drivers::db::redis_driver::{
    ListPushSide, RedisBlob, RedisBlobEncoding, RedisCommandResult, RedisDatabaseInfo, RedisScanResult, RedisValue,
    redis_key_bytes_to_display, redis_key_bytes_to_raw, redis_key_raw_to_bytes,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedRedisBlob {
    Utf8(String),
    Binary { bytes_len: usize, hex_preview: String },
}

impl DecodedRedisBlob {
    pub fn display_compact(&self) -> String {
        match self {
            Self::Utf8(s) => s.clone(),
            Self::Binary { bytes_len, hex_preview } => {
                if hex_preview.is_empty() {
                    format!("<binary {bytes_len} B>")
                } else {
                    format!("<binary {bytes_len} B: {hex_preview}>")
                }
            }
        }
    }
}

/// Decodes a `RedisBlob` from base64 into human-readable UTF-8 text or a hex summary.
pub fn decode_redis_blob(blob: &RedisBlob) -> DecodedRedisBlob {
    let bytes = decode_base64_rfc4648(&blob.raw_base64).unwrap_or_else(|| blob.raw_base64.as_bytes().to_vec());
    if blob.encoding == RedisBlobEncoding::Utf8
        && let Ok(text) = std::str::from_utf8(&bytes)
    {
        return DecodedRedisBlob::Utf8(text.to_string());
    }
    if blob.encoding != RedisBlobEncoding::Binary
        && let Ok(text) = std::str::from_utf8(&bytes)
    {
        return DecodedRedisBlob::Utf8(text.to_string());
    }
    let hex_preview = bytes.iter().take(32).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
    let suffix = if bytes.len() > 32 { " …" } else { "" };
    DecodedRedisBlob::Binary { bytes_len: bytes.len(), hex_preview: format!("{hex_preview}{suffix}") }
}

fn decode_base64_rfc4648(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Some(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                pad += 1;
                vals[i] = 0;
            } else {
                vals[i] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' | b'-' => 62,
                    b'/' | b'_' => 63,
                    _ => return None,
                };
            }
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad == 0 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Some(out)
}

async fn ensure_writable(state: &AppState, conn_id: &str, op: &str) -> Result<(), String> {
    let locked = {
        let configs = state.configs.read().await;
        configs.get(conn_id).filter(|c| c.read_only).map(|c| c.name.clone())
    };
    if let Some(name) = locked
        && !state.write_unlock_windows.is_active(conn_id).await
    {
        return Err(format!("Connection \"{name}\" is read-only ({op} blocked)."));
    }
    Ok(())
}

fn is_readonly_redis_cmd(command: &str) -> bool {
    let mut parts = command.split_whitespace();
    let verb = parts.next().unwrap_or_default().to_ascii_uppercase();
    let sub = parts.next().unwrap_or_default().to_ascii_uppercase();
    match verb.as_str() {
        "GET" | "MGET" | "EXISTS" | "TTL" | "PTTL" | "TYPE" | "OBJECT" | "STRLEN" | "GETRANGE" | "HGET" | "HMGET"
        | "HGETALL" | "HKEYS" | "HVALS" | "HLEN" | "HEXISTS" | "LRANGE" | "LLEN" | "LINDEX" | "SMEMBERS" | "SCARD"
        | "SISMEMBER" | "ZRANGE" | "ZREVRANGE" | "ZRANGEBYSCORE" | "ZCARD" | "ZSCORE" | "ZRANK" | "XLEN" | "XRANGE"
        | "XREVRANGE" | "XINFO" | "SCAN" | "SSCAN" | "HSCAN" | "ZSCAN" | "KEYS" | "DBSIZE" | "INFO" | "PING"
        | "ECHO" | "TIME" | "SELECT" => true,
        "CONFIG" => sub == "GET",
        "SLOWLOG" => matches!(sub.as_str(), "GET" | "LEN" | ""),
        "CLIENT" => matches!(sub.as_str(), "LIST" | "INFO" | "ID"),
        _ => false,
    }
}

pub async fn redis_list_dbs(state: Arc<AppState>, conn_id: String) -> Result<Vec<RedisDatabaseInfo>, String> {
    redis_list_databases_core(&state, &conn_id).await
}

pub async fn redis_scan(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    cursor: u64,
    pattern: String,
    count: usize,
) -> Result<RedisScanResult, String> {
    redis_scan_keys_batch_core(&state, &conn_id, db, cursor, &pattern, count, 3, true).await
}

pub async fn redis_get(state: Arc<AppState>, conn_id: String, db: u32, key: String) -> Result<RedisValue, String> {
    redis_get_value_in_db_core(&state, &conn_id, db, &key).await
}

/// Refuses to save over what another program wrote, or to bring back a key it deleted: `read` is
/// the value the user has been editing. Redis has no write that depends on the old value, so a
/// change in the moment between this check and the write is still possible.
pub async fn redis_unchanged(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    read: Option<RedisValue>,
) -> Result<(), String> {
    let Some(read) = read.filter(|read| read.key_raw == key) else {
        return Err("The key is not open any more. Nothing was saved.".to_string());
    };
    let now = redis_get(state, conn_id, db, key).await?;
    let data = |value: &RedisValue| serde_json::to_value(&value.data).map_err(|e| e.to_string());
    if data(&read)? == data(&now)? {
        return Ok(());
    }
    Err("Another program changed or deleted this key since it was read. Nothing was saved. \
         Copy your text, then refresh to see the key as it is now."
        .to_string())
}

pub async fn redis_set_string(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    value: String,
    ttl: Option<i64>,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "SET").await?;
    redis_set_string_in_db_core(&state, &conn_id, db, &key, &value, ttl).await
}

pub async fn redis_delete_key(state: Arc<AppState>, conn_id: String, db: u32, key: String) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "DEL").await?;
    redis_delete_key_in_db_core(&state, &conn_id, db, &key).await
}

pub async fn redis_set_ttl(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    ttl: i64,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "EXPIRE/PERSIST").await?;
    redis_set_ttl_in_db_core(&state, &conn_id, db, &key, ttl).await
}

/// What people see of a key. Everywhere else a key travels in the engine's encoding of its bytes.
pub fn redis_key_name(key: &str) -> String {
    redis_key_raw_to_bytes(key).map_or_else(|_| key.to_owned(), |bytes| redis_key_bytes_to_display(&bytes))
}

/// The engine's encoding of a name that somebody typed.
pub fn redis_key_of_name(name: &str) -> String {
    redis_key_bytes_to_raw(name.as_bytes())
}

/// The content of a key that is about to be created.
#[derive(Clone, Debug)]
pub enum NewRedisValue {
    Text(String),
    HashField(String, String),
    ListItem(String),
    SetMember(String),
    ScoredMember(String),
}

/// Creates a key. One that is there already stays as it is, and that is an error.
pub async fn redis_create_key(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    value: NewRedisValue,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "SET").await?;
    if redis_get_ttl_in_db_core(&state, &conn_id, db, &key).await? != -2 {
        return Err(format!("The key \"{}\" exists already.", redis_key_name(&key)));
    }
    match value {
        NewRedisValue::Text(text) => redis_set_string(state, conn_id, db, key, text, None).await,
        NewRedisValue::HashField(field, text) => redis_hash_set(state, conn_id, db, key, field, text, None).await,
        NewRedisValue::ListItem(item) => {
            redis_list_push(state, conn_id, db, key, item, None, ListPushSide::Right).await
        }
        NewRedisValue::SetMember(member) => redis_set_add(state, conn_id, db, key, member, None).await,
        NewRedisValue::ScoredMember(member) => redis_zadd(state, conn_id, db, key, member, 1.0, None).await,
    }
}

/// `new_name` is what was typed. The server refuses a name that is taken.
pub async fn redis_rename_key(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    new_name: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "RENAME").await?;
    redis_rename_key_in_db_core(&state, &conn_id, db, &key, &redis_key_of_name(&new_name)).await
}

pub async fn redis_hash_set(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    field: String,
    value: String,
    ttl: Option<i64>,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "HSET").await?;
    redis_hash_set_in_db_core(&state, &conn_id, db, &key, &field, &value, ttl).await
}

pub async fn redis_hash_del(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    field: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "HDEL").await?;
    redis_hash_del_in_db_core(&state, &conn_id, db, &key, &field).await
}

pub async fn redis_list_push(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    value: String,
    ttl: Option<i64>,
    side: ListPushSide,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "LPUSH/RPUSH").await?;
    redis_list_push_in_db_core(&state, &conn_id, db, &key, &value, ttl, side).await
}

pub async fn redis_list_set(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    index: i64,
    value: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "LSET").await?;
    redis_list_set_in_db_core(&state, &conn_id, db, &key, index, &value).await
}

pub async fn redis_list_remove(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    index: i64,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "LREM").await?;
    redis_list_remove_in_db_core(&state, &conn_id, db, &key, index).await
}

pub async fn redis_set_add(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    member: String,
    ttl: Option<i64>,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "SADD").await?;
    redis_set_add_in_db_core(&state, &conn_id, db, &key, &member, ttl).await
}

pub async fn redis_set_remove(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    member: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "SREM").await?;
    redis_set_remove_in_db_core(&state, &conn_id, db, &key, &member).await
}

pub async fn redis_zadd(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    member: String,
    score: f64,
    ttl: Option<i64>,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "ZADD").await?;
    redis_zadd_in_db_core(&state, &conn_id, db, &key, &member, score, ttl).await
}

pub async fn redis_zrem(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    member: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "ZREM").await?;
    redis_zrem_in_db_core(&state, &conn_id, db, &key, &member).await
}

pub async fn redis_stream_add(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    entry_id: String,
    fields: Vec<(String, String)>,
    ttl: Option<i64>,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "XADD").await?;
    redis_stream_add_in_db_core(&state, &conn_id, db, &key, &entry_id, fields, ttl).await
}

pub async fn redis_json_set(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    value: String,
    ttl: Option<i64>,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "JSON.SET").await?;
    redis_json_set_in_db_core(&state, &conn_id, db, &key, &value, ttl).await
}

pub async fn redis_exec(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    command: String,
) -> Result<RedisCommandResult, String> {
    if !is_readonly_redis_cmd(&command) {
        ensure_writable(&state, &conn_id, "Redis CLI write").await?;
    }
    redis_execute_command_core(&state, &conn_id, db, &command, false).await
}

pub async fn redis_slowlog(
    state: Arc<AppState>,
    conn_id: String,
    count: usize,
) -> Result<Vec<serde_json::Value>, String> {
    let entries = redis_slowlog_get_core(&state, &conn_id, count, None, None).await?;
    Ok(entries.into_iter().filter_map(|e| serde_json::to_value(e).ok()).collect())
}

pub async fn doc_list_collections(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
) -> Result<Vec<CollectionInfo>, String> {
    list_collections_core(&state, &conn_id, &db).await
}

/// Which documents of a collection to show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentQuery {
    pub collection: String,
    pub filter: String,
    pub sort: String,
}

pub const DOCUMENT_PAGE: u64 = 100;

/// `cursor` is what the previous page returned, for stores that cannot skip.
pub async fn doc_find(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    query: DocumentQuery,
    skip: u64,
    cursor: Option<String>,
) -> Result<DocumentQueryResult, String> {
    let text = |text: &str| (!text.trim().is_empty()).then(|| text.to_string());
    let (filter, sort) = (text(&query.filter), text(&query.sort));
    find_documents_core(
        &state,
        &conn_id,
        &db,
        &query.collection,
        skip,
        DOCUMENT_PAGE as i64,
        filter.as_deref(),
        None,
        sort.as_deref(),
        None,
        cursor.as_deref(),
        false,
    )
    .await
}

pub async fn doc_insert(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
    doc_json: String,
) -> Result<String, String> {
    ensure_writable(&state, &conn_id, "insert document").await?;
    insert_document_core(&state, &conn_id, &db, &collection, &doc_json, None).await
}

const DOCUMENT_GONE: &str = "The document no longer exists on the server. Nothing was changed.";

/// The `_id` in the form DBX's MongoDB driver takes as text. A string is marked, because it
/// would otherwise also match an ObjectId or a number that is written the same.
fn mongo_id_text(id: &serde_json::Value) -> Result<String, String> {
    match id {
        serde_json::Value::String(text) => {
            Ok(format!("__dbx_mongo_string_id__{}", serde_json::Value::String(text.clone())))
        }
        serde_json::Value::Object(wrapper) if wrapper.keys().all(|key| key.starts_with('$')) => Ok(id.to_string()),
        _ => Err("A document with this kind of _id cannot be changed here.".into()),
    }
}

/// Replaces a MongoDB document. Both sides are canonical Extended JSON, in which every value has
/// its type. Refused if the document on the server is no longer `original`.
pub async fn mongo_replace(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
    original: serde_json::Value,
    edited: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "replace document").await?;
    let value: serde_json::Value = serde_json::from_str(&edited).map_err(|e| format!("Invalid JSON: {e}"))?;
    let id = original.get("_id").ok_or("The document has no _id.")?;
    if value.get("_id") != Some(id) {
        return Err("The _id of a document cannot be changed. Insert a new document instead.".into());
    }
    let id_text = mongo_id_text(id)?;
    // MongoDB has no condition for "still the same document", so a change in the moment between
    // the two calls is not noticed.
    let filter = serde_json::json!({ "_id": id }).to_string();
    let found = find_documents_core_with_total(
        &state,
        &conn_id,
        &db,
        &collection,
        0,
        2,
        Some(&filter),
        None,
        None,
        None,
        None,
        false,
        false,
    )
    .await?;
    let current = found.extended_documents.unwrap_or_default().into_iter().find(|doc| doc.get("_id") == Some(id));
    match current {
        None => return Err(DOCUMENT_GONE.into()),
        Some(current) if current != original => {
            return Err("The document was changed on the server since it was loaded. Nothing was saved.".into());
        }
        Some(_) => {}
    }
    update_document_core(&state, &conn_id, &db, &collection, &id_text, &edited, None).await.map(|_| ())
}

/// Deletes the MongoDB document with this `_id`, in canonical Extended JSON.
pub async fn mongo_delete(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
    id: serde_json::Value,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "delete document").await?;
    let id = match id {
        serde_json::Value::Object(bson_document) if !bson_document.keys().any(|key| key.starts_with('$')) => {
            DocumentDeleteId::MongoDocument { bson_document }
        }
        id => DocumentDeleteId::Text(mongo_id_text(&id)?),
    };
    match delete_document_core_with_type(&state, &conn_id, &db, &collection, id, None, None).await? {
        0 => Err(DOCUMENT_GONE.into()),
        _ => Ok(()),
    }
}

/// Statistics and indexes. One can be refused without the other, which is then told.
pub async fn mongo_stats_and_indexes(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
) -> Result<(serde_json::Value, Vec<serde_json::Value>, Option<String>), String> {
    let json = |value: Result<serde_json::Value, serde_json::Error>| value.map_err(|e| e.to_string());
    let stats = mongo_collection_stats_core(&state, &conn_id, &db, &collection, None).await;
    let stats = stats.and_then(|stats| json(serde_json::to_value(stats)));
    let indexes = mongo_list_index_specs_core(&state, &conn_id, &db, &collection).await;
    let indexes = indexes.and_then(|specs| specs.into_iter().map(|spec| json(serde_json::to_value(spec))).collect());
    match (stats, indexes) {
        (Err(error), Err(_)) => Err(error),
        (Ok(stats), Err(error)) => Ok((stats, Vec::new(), Some(format!("The indexes could not be read: {error}")))),
        (stats, Ok(indexes)) => {
            let problem = stats.as_ref().err().map(|error| format!("The statistics could not be read: {error}"));
            Ok((stats.unwrap_or_default(), indexes, problem))
        }
    }
}

/// The stage that makes an aggregation write to a collection. MongoDB takes it only at the top level.
pub fn aggregation_write_stage(pipeline: &str) -> Result<Option<&'static str>, String> {
    let stages: Vec<serde_json::Map<String, serde_json::Value>> = serde_json::from_str(pipeline)
        .map_err(|e| format!("A pipeline is a JSON array of stages, such as [{{\"$match\": {{}}}}]: {e}"))?;
    Ok(["$out", "$merge"].into_iter().find(|write| stages.iter().any(|stage| stage.contains_key(*write))))
}

/// The options of an aggregation, with the one that asks for the plan. They become parts of the
/// server's command, so those that would replace the pipeline are refused.
fn aggregation_options(options: &str, explain: bool) -> Result<String, String> {
    let mut options = json_object(options).map_err(|e| format!("The options: {e}"))?;
    if let Some(key) = ["aggregate", "pipeline"].into_iter().find(|key| options.contains_key(*key)) {
        return Err(format!("The options cannot contain \"{key}\"."));
    }
    if explain {
        options.insert("explain".into(), true.into());
    }
    Ok(serde_json::Value::Object(options).to_string())
}

fn json_object(text: &str) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    if text.trim().is_empty() {
        return Ok(Default::default());
    }
    serde_json::from_str(text).map_err(|e| format!("not a JSON object: {e}"))
}

/// Runs a pipeline and returns the first [`DOCUMENT_PAGE`] documents. If there are more, `total` is
/// one above that. With `explain`, the server's plan is the only document and nothing is written.
pub async fn mongo_aggregate(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
    pipeline: String,
    options: String,
    explain: bool,
) -> Result<DocumentQueryResult, String> {
    let options = aggregation_options(&options, explain)?;
    if let Some(stage) = aggregation_write_stage(&pipeline)?
        && !explain
    {
        ensure_writable(&state, &conn_id, stage).await?;
    }
    let limit = Some(DOCUMENT_PAGE as usize);
    mongo_aggregate_documents_core(&state, &conn_id, &db, &collection, &pipeline, limit, Some(&options)).await
}

/// A new MongoDB index, as typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MongoIndexDraft {
    /// Such as `{"customer": 1, "at": -1}`.
    pub keys: String,
    /// Empty for the name that MongoDB gives.
    pub name: String,
    pub unique: bool,
    pub sparse: bool,
    pub expire_after_seconds: String,
    pub partial_filter: String,
    /// Any other option, as JSON.
    pub options: String,
}

impl MongoIndexDraft {
    pub fn options_json(&self) -> Result<String, String> {
        let mut options = json_object(&self.options).map_err(|e| format!("The other options: {e}"))?;
        let mut set = |key: &str, value: serde_json::Value| match options.insert(key.into(), value) {
            Some(_) => Err(format!("\"{key}\" is in the other options too. Enter it once.")),
            None => Ok(()),
        };
        if !self.name.trim().is_empty() {
            set("name", self.name.trim().into())?;
        }
        if self.unique {
            set("unique", true.into())?;
        }
        if self.sparse {
            set("sparse", true.into())?;
        }
        if !self.expire_after_seconds.trim().is_empty() {
            let seconds = self.expire_after_seconds.trim().parse::<i32>().ok().filter(|seconds| *seconds >= 0);
            set("expireAfterSeconds", seconds.ok_or("The time to live is a number of seconds.")?.into())?;
        }
        if !self.partial_filter.trim().is_empty() {
            let filter = json_object(&self.partial_filter).map_err(|e| format!("The partial filter: {e}"))?;
            set("partialFilterExpression", filter.into())?;
        }
        Ok(serde_json::Value::Object(options).to_string())
    }
}

/// Creates an index and returns its name. MongoDB answers a request for an index that is already
/// there as if it had created it, so that is told.
pub async fn mongo_create_index(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
    draft: MongoIndexDraft,
) -> Result<String, String> {
    ensure_writable(&state, &conn_id, "create index").await?;
    let options = draft.options_json()?;
    let before = mongo_list_index_specs_core(&state, &conn_id, &db, &collection).await?;
    let name = mongo_create_index_core(&state, &conn_id, &db, &collection, &draft.keys, Some(&options)).await?;
    if before.iter().any(|index| index.name == name) {
        return Err(format!("The index \"{name}\" was there already. Nothing was changed."));
    }
    Ok(name)
}

pub async fn mongo_drop_index(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
    name: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "delete index").await?;
    let index = serde_json::Value::String(name.clone()).to_string();
    let done = mongo_drop_indexes_core(&state, &conn_id, &db, &collection, Some(&index), true).await?;
    match done.failures.first() {
        Some(failure) => Err(failure.message.clone()),
        None if !done.dropped_names.contains(&name) => {
            Err(format!("The server did not say that it deleted \"{name}\". Look at the list."))
        }
        None => Ok(()),
    }
}

pub async fn vector_list_collections(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
) -> Result<Vec<dbx_core::db::vector_driver::CollectionInfo>, String> {
    dbx_core::schema::list_vector_collections_core(&state, &conn_id, &db).await
}

pub async fn vector_collection_detail(
    state: Arc<AppState>,
    conn_id: String,
    db: String,
    collection: String,
) -> Result<dbx_core::db::vector_driver::CollectionInfo, String> {
    dbx_core::schema::get_vector_collection_detail_core(&state, &conn_id, &db, &collection).await
}

pub async fn mq_cluster_and_topics(
    state: Arc<AppState>,
    conn_id: String,
    tenant: String,
    namespace: String,
) -> Result<(MqClusterInfo, Vec<TopicInfo>), String> {
    let info = mq_test_connection_core(&state, &conn_id).await?;
    let topics = mq_list_topics_core(
        &state,
        &conn_id,
        NamespaceRef { tenant, namespace },
        ListTopicsOpts { include_non_persistent: true },
    )
    .await?;
    Ok((info, topics))
}

pub async fn consul_list_keys(state: Arc<AppState>, conn_id: String, prefix: String) -> Result<Vec<String>, String> {
    consul_list_prefix_core(&state, &conn_id, &prefix, 500, None)
        .await
        .map(|resp| resp.keys.into_iter().map(|i| i.key).collect())
}

pub async fn consul_get_key(state: Arc<AppState>, conn_id: String, key: String) -> Result<String, String> {
    let res = consul_get_core(&state, &conn_id, &key).await?;
    Ok(res.value.map(|v| v.data).unwrap_or_default())
}

pub async fn consul_put_key(state: Arc<AppState>, conn_id: String, key: String, value: String) -> Result<bool, String> {
    ensure_writable(&state, &conn_id, "put key").await?;
    let kv = KvValue { encoding: KvValueEncoding::Utf8, data: value };
    consul_put_core(&state, &conn_id, &key, kv, KvPutOptions::default()).await.map(|_| true)
}

pub async fn consul_delete_key(state: Arc<AppState>, conn_id: String, key: String) -> Result<bool, String> {
    ensure_writable(&state, &conn_id, "delete key").await?;
    consul_delete_core(&state, &conn_id, &key, KvDeleteOptions::default()).await.map(|r| r.deleted > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_and_binary_redis_blobs() {
        let utf8 = RedisBlob {
            encoding: RedisBlobEncoding::Utf8,
            raw_base64: "eyJ1c2VyX2lkIjoxMDQsIm9yZyI6Im5vcnRod2luZCIsInJvbGUiOiJhZG1pbiJ9".into(),
        };
        assert_eq!(
            decode_redis_blob(&utf8),
            DecodedRedisBlob::Utf8("{\"user_id\":104,\"org\":\"northwind\",\"role\":\"admin\"}".into())
        );

        let bin = RedisBlob { encoding: RedisBlobEncoding::Binary, raw_base64: "//79".into() };
        assert_eq!(decode_redis_blob(&bin), DecodedRedisBlob::Binary { bytes_len: 3, hex_preview: "ff fe fd".into() });
    }

    #[test]
    fn an_aggregation_that_writes_is_recognized() {
        assert_eq!(aggregation_write_stage(r#"[{"$match": {"$out": 1}}, {"$limit": 5}]"#), Ok(None));
        assert_eq!(aggregation_write_stage(r#"[{"$match": {}}, {"$out": "copy"}]"#), Ok(Some("$out")));
        assert_eq!(aggregation_write_stage(r#"[{"$merge": {"into": "copy"}}]"#), Ok(Some("$merge")));
        for wrong in ["", "{}", "[1]", "[{]"] {
            assert!(aggregation_write_stage(wrong).is_err(), "{wrong}");
        }
        assert_eq!(aggregation_options(" ", false).unwrap(), "{}");
        assert_eq!(aggregation_options(r#"{"explain": false}"#, true).unwrap(), r#"{"explain":true}"#);
        // It would replace the pipeline that was looked at.
        assert!(aggregation_options(r#"{"pipeline": [{"$out": "copy"}]}"#, false).is_err());
    }

    #[test]
    fn the_options_of_an_index_are_put_together() {
        let draft = MongoIndexDraft {
            name: " soon ".into(),
            unique: true,
            expire_after_seconds: "60".into(),
            partial_filter: r#"{"paid": false}"#.into(),
            options: r#"{"hidden": true}"#.into(),
            ..MongoIndexDraft::default()
        };
        let options: serde_json::Value = serde_json::from_str(&draft.options_json().unwrap()).unwrap();
        let expected = serde_json::json!({ "hidden": true, "name": "soon", "unique": true, "expireAfterSeconds": 60,
            "partialFilterExpression": { "paid": false } });
        assert_eq!(options, expected);
        assert_eq!(MongoIndexDraft::default().options_json().unwrap(), "{}");
        let wrong = |change: fn(&mut MongoIndexDraft)| {
            let mut draft = draft.clone();
            change(&mut draft);
            draft.options_json().unwrap_err()
        };
        assert!(wrong(|draft| draft.expire_after_seconds = "1 day".into()).contains("seconds"));
        assert!(wrong(|draft| draft.options = r#"{"unique": false}"#.into()).contains("once"));
        assert!(wrong(|draft| draft.partial_filter = "[]".into()).contains("partial filter"));
    }
}
