use std::sync::Arc;

use dbx_core::agent_kv::{KvDeleteOptions, KvPutOptions, KvValue, KvValueEncoding};
use dbx_core::connection::AppState;
use dbx_core::consul::{consul_delete_core, consul_get_core, consul_list_prefix_core, consul_put_core};
use dbx_core::document_ops::{
    CollectionInfo, DocumentDeleteId, delete_document_core_with_type, find_documents_core,
    find_documents_core_with_total, insert_document_core, list_collections_core, update_document_core,
};
use dbx_core::mongo_ops::{mongo_collection_stats_core, mongo_list_index_specs_core};
use dbx_core::mq::service::{mq_list_topics_core, mq_test_connection_core};
use dbx_core::mq::types::{ListTopicsOpts, MqClusterInfo, NamespaceRef, TopicInfo};
use dbx_core::redis_ops::{
    redis_delete_key_in_db_core, redis_execute_command_core, redis_get_value_in_db_core, redis_hash_del_in_db_core,
    redis_hash_set_in_db_core, redis_json_set_in_db_core, redis_list_databases_core, redis_list_push_in_db_core,
    redis_list_remove_in_db_core, redis_list_set_in_db_core, redis_rename_key_in_db_core, redis_scan_keys_batch_core,
    redis_set_add_in_db_core, redis_set_remove_in_db_core, redis_set_string_in_db_core, redis_set_ttl_in_db_core,
    redis_slowlog_get_core, redis_stream_add_in_db_core, redis_zadd_in_db_core, redis_zrem_in_db_core,
};
use dbx_drivers::db::document_result::DocumentQueryResult;
use dbx_drivers::db::redis_driver::{
    ListPushSide, RedisBlob, RedisBlobEncoding, RedisCommandResult, RedisDatabaseInfo, RedisScanResult, RedisValue,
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

pub async fn redis_rename_key(
    state: Arc<AppState>,
    conn_id: String,
    db: u32,
    key: String,
    new_key: String,
) -> Result<(), String> {
    ensure_writable(&state, &conn_id, "RENAME").await?;
    redis_rename_key_in_db_core(&state, &conn_id, db, &key, &new_key).await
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
}
