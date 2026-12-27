//! How strictly a server's certificate is checked, in the words of each driver. The drivers
//! differ in what they do when nothing is said: PostgreSQL and MySQL accept any certificate,
//! Redis and MongoDB check it.

use dbx_types::models::connection::{DatabaseType, sqlserver_url_param, sqlserver_url_param_parts};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertificateCheck {
    /// Encrypts only. Someone in between can pose as the server.
    None,
    /// The certificate must come from a trusted authority.
    Authority,
    /// It must also be issued for this host name.
    Identity,
}

/// How a driver is told about the check.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Postgres,
    MySql,
    SqlServer,
    Redis,
    Mongo,
    Tibero,
}

fn family(db_type: DatabaseType) -> Option<Family> {
    Some(match db_type {
        DatabaseType::Postgres | DatabaseType::Redshift => Family::Postgres,
        DatabaseType::Mysql | DatabaseType::Doris | DatabaseType::StarRocks => Family::MySql,
        DatabaseType::SqlServer => Family::SqlServer,
        DatabaseType::Redis => Family::Redis,
        DatabaseType::MongoDb => Family::Mongo,
        DatabaseType::Tibero => Family::Tibero,
        _ => return None,
    })
}

impl CertificateCheck {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Encrypt only",
            Self::Authority => "Verify CA",
            Self::Identity => "Verify CA and host",
        }
    }

    /// The checks the driver of `db_type` can do. Empty when it offers no choice.
    pub fn choices(db_type: DatabaseType) -> &'static [Self] {
        match family(db_type) {
            Some(Family::Postgres | Family::MySql) => &[Self::None, Self::Authority, Self::Identity],
            Some(_) => &[Self::None, Self::Identity],
            None => &[],
        }
    }

    /// The check that a connection with these parameters gets.
    pub fn from_params(db_type: DatabaseType, params: Option<&str>) -> Self {
        let Some(family) = family(db_type) else { return Self::None };
        let find = |matches: fn(&str) -> bool| {
            let mut pairs = split(family, params).into_iter().filter_map(|part| part.split_once('='));
            pairs.find(|(key, _)| matches(key)).map(|(_, value)| value.to_ascii_lowercase().replace('-', "_"))
        };
        let is_true = |value: Option<String>| value.is_some_and(|v| ["true", "yes", "1"].contains(&v.trim()));
        match family {
            Family::Postgres | Family::MySql => match find(is_mode).as_deref() {
                Some("verify_ca") => Self::Authority,
                Some("verify_full" | "verify_identity") => Self::Identity,
                _ => Self::None,
            },
            Family::SqlServer => {
                let value =
                    |key| sqlserver_url_param(params, key).ok().flatten().unwrap_or_default().to_ascii_lowercase();
                // Windows and Entra sign-ins check the server unless told otherwise.
                let checks_by_default =
                    value("sqlserverAuth") == "windows" || value("authentication").starts_with("activedirectory");
                match value("trustServerCertificate").trim() {
                    "false" | "no" | "0" => Self::Identity,
                    "" if checks_by_default => Self::Identity,
                    _ => Self::None,
                }
            }
            Family::Redis | Family::Tibero => {
                let bare = split(family, params).iter().any(|part| part.eq_ignore_ascii_case("insecure"));
                if bare || is_true(find(is_redis_insecure)) { Self::None } else { Self::Identity }
            }
            Family::Mongo => {
                if is_true(find(is_mongo_insecure)) {
                    Self::None
                } else {
                    Self::Identity
                }
            }
        }
    }

    /// Puts the check into the parameters and leaves all others alone. A mode the user wrote
    /// for something else, such as `disabled`, stays.
    pub fn apply(self, db_type: DatabaseType, params: Option<&str>) -> Option<String> {
        let Some(family) = family(db_type) else { return params.map(str::to_string) };
        if self == Self::from_params(db_type, params) {
            return params.map(str::to_string);
        }
        let ours = match (family, self) {
            (Family::Postgres | Family::MySql, Self::None) => None,
            (Family::Postgres | Family::MySql, Self::Authority) => Some("ssl-mode=verify_ca"),
            (Family::Postgres | Family::MySql, Self::Identity) => Some("ssl-mode=verify_identity"),
            (Family::SqlServer, Self::None) => Some("trustServerCertificate=true"),
            (Family::SqlServer, _) => Some("trustServerCertificate=false"),
            (Family::Redis | Family::Tibero, Self::None) => Some("insecure=true"),
            (Family::Mongo, Self::None) => Some("tlsAllowInvalidCertificates=true"),
            (Family::Redis | Family::Tibero | Family::Mongo, _) => None,
        };
        let mut parts = without_check(family, params);
        parts.extend(ours);
        (!parts.is_empty()).then(|| parts.join("&"))
    }

    /// The parameters of a connection whose TLS switch is off: without a check that would
    /// turn TLS on again.
    pub fn remove(db_type: DatabaseType, params: Option<&str>) -> Option<String> {
        match family(db_type) {
            Some(family) if Self::from_params(db_type, params) != Self::None => {
                let parts = without_check(family, params);
                (!parts.is_empty()).then(|| parts.join("&"))
            }
            _ => params.map(str::to_string),
        }
    }
}

fn split(family: Family, params: Option<&str>) -> Vec<&str> {
    let parts: Vec<&str> = match family {
        Family::SqlServer => sqlserver_url_param_parts(params).into_iter().map(|(_, part)| part).collect(),
        Family::Redis => params.unwrap_or_default().split(['&', ';']).collect(),
        _ => params.unwrap_or_default().split('&').collect(),
    };
    parts.into_iter().map(|part| part.trim().trim_start_matches('?')).filter(|part| !part.is_empty()).collect()
}

fn without_check(family: Family, params: Option<&str>) -> Vec<&str> {
    let is_check = match family {
        Family::Postgres | Family::MySql => is_mode,
        Family::SqlServer => |key: &str| key.trim().eq_ignore_ascii_case("trustServerCertificate"),
        Family::Redis | Family::Tibero => is_redis_insecure,
        Family::Mongo => is_mongo_insecure,
    };
    split(family, params)
        .into_iter()
        .filter(|part| !is_check(part.split_once('=').map_or(*part, |(key, _)| key)))
        .collect()
}

/// The parameter names under which a driver looks for the authority, client certificate and
/// client key. The others are read from the connection itself.
fn file_params(family: Family) -> [Option<&'static str>; 3] {
    match family {
        Family::Postgres => [Some("sslrootcert"), Some("sslcert"), Some("sslkey")],
        Family::MySql => [None, Some("ssl-cert"), Some("ssl-key")],
        Family::SqlServer => [Some("sslrootcert"), None, None],
        Family::Mongo => [None, Some("tlsCertificateKeyFile"), None],
        Family::Redis | Family::Tibero => [None; 3],
    }
}

/// Which of the authority, client certificate and client key the driver of `db_type` uses.
pub fn certificate_files(db_type: DatabaseType) -> [bool; 3] {
    match family(db_type) {
        Some(Family::Postgres | Family::MySql | Family::Redis) => [true; 3],
        Some(Family::SqlServer | Family::Tibero) => [true, false, false],
        // One file holds both the certificate and its key.
        Some(Family::Mongo) => [true, true, false],
        None => [true; 3],
    }
}

/// Puts the certificate files (authority, client certificate, client key) into the parameters.
pub fn with_certificate_files(db_type: DatabaseType, params: Option<&str>, files: [&str; 3]) -> Option<String> {
    let Some(family) = family(db_type) else { return params.map(str::to_string) };
    let names = file_params(family);
    let ours = |part: &str| {
        part.split_once('=')
            .is_some_and(|(key, _)| names.iter().flatten().any(|name| name.eq_ignore_ascii_case(key.trim())))
    };
    let mut parts: Vec<String> =
        split(family, params).into_iter().filter(|part| !ours(part)).map(str::to_string).collect();
    for (name, file) in names.into_iter().zip(files) {
        if let (Some(name), false) = (name, file.trim().is_empty()) {
            parts.push(format!("{name}={}", percent_encoded(file.trim())));
        }
    }
    (!parts.is_empty()).then(|| parts.join("&"))
}

/// The certificate files (authority, client certificate, client key) that the parameters name.
pub fn certificate_files_in(db_type: DatabaseType, params: Option<&str>) -> [String; 3] {
    let Some(family) = family(db_type) else { return Default::default() };
    file_params(family).map(|name| {
        let Some(name) = name else { return String::new() };
        split(family, params)
            .into_iter()
            .filter_map(|part| part.split_once('='))
            .find(|(key, _)| name.eq_ignore_ascii_case(key.trim()))
            .map(|(_, file)| super::percent_decoded(file))
            .unwrap_or_default()
    })
}

/// The parameters without the ones that have fields of their own on the SSL tab.
pub fn other_params(db_type: DatabaseType, params: Option<&str>) -> String {
    let params = CertificateCheck::remove(db_type, params);
    with_certificate_files(db_type, params.as_deref(), [""; 3]).unwrap_or_default()
}

fn percent_encoded(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_./:".contains(&byte);
    text.bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

fn is_mode(key: &str) -> bool {
    key.eq_ignore_ascii_case("ssl-mode") || key.eq_ignore_ascii_case("sslmode")
}

fn is_redis_insecure(key: &str) -> bool {
    ["insecure", "tls_insecure", "accept_invalid_certs"].iter().any(|name| key.trim().eq_ignore_ascii_case(name))
}

fn is_mongo_insecure(key: &str) -> bool {
    ["tlsAllowInvalidCertificates", "tlsAllowInvalidHostnames", "tlsInsecure"]
        .iter()
        .any(|name| key.trim().eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    use CertificateCheck::{Authority, Identity, None as Unchecked};

    #[test]
    fn certificate_files_in_the_parameters_reach_their_fields() {
        let pg = DatabaseType::Postgres;
        let params = Some("sslmode=verify-ca&sslrootcert=/a%20b/ca.pem&application_name=x");
        assert_eq!(certificate_files_in(pg, params), ["/a b/ca.pem".to_string(), String::new(), String::new()]);
        assert_eq!(other_params(pg, params), "application_name=x");
        let saved = with_certificate_files(pg, Some("application_name=x"), ["/a b/ca.pem", "", ""]);
        assert_eq!(certificate_files_in(pg, saved.as_deref())[0], "/a b/ca.pem");
        assert_eq!(other_params(DatabaseType::Sqlite, Some("mode=ro")), "mode=ro");
    }

    #[test]
    fn the_check_changes_only_its_own_parameter() {
        let pg = DatabaseType::Postgres;
        assert_eq!(
            Authority.apply(pg, Some("charset=utf8&sslmode=require")).as_deref(),
            Some("charset=utf8&ssl-mode=verify_ca")
        );
        assert_eq!(Identity.apply(pg, None).as_deref(), Some("ssl-mode=verify_identity"));
        assert_eq!(Unchecked.apply(pg, Some("ssl-mode=verify_ca")), None);
        assert_eq!(Unchecked.apply(pg, Some("ssl-mode=disabled")).as_deref(), Some("ssl-mode=disabled"));
        assert_eq!(CertificateCheck::remove(pg, Some("a=b&ssl-mode=verify_ca")).as_deref(), Some("a=b"));
        assert_eq!(CertificateCheck::from_params(pg, Some("a=b&sslmode=verify-full")), Identity);
    }

    #[test]
    fn every_choice_is_read_back_as_it_was_made() {
        for db_type in [
            DatabaseType::Postgres,
            DatabaseType::Mysql,
            DatabaseType::SqlServer,
            DatabaseType::Redis,
            DatabaseType::MongoDb,
        ] {
            for &check in CertificateCheck::choices(db_type) {
                for before in [None, Some("x=1")] {
                    let mut params = before.map(str::to_string);
                    for step in [check, Identity, Unchecked, check] {
                        params = step.apply(db_type, params.as_deref());
                        assert_eq!(CertificateCheck::from_params(db_type, params.as_deref()), step, "{db_type:?}");
                    }
                    assert_eq!(params.is_some_and(|p| p.contains("x=1")), before.is_some());
                }
            }
        }
    }

    #[test]
    fn drivers_that_check_by_default_are_shown_that_way() {
        assert_eq!(CertificateCheck::from_params(DatabaseType::Redis, None), Identity);
        assert_eq!(CertificateCheck::from_params(DatabaseType::Redis, Some("insecure")), Unchecked);
        assert_eq!(CertificateCheck::from_params(DatabaseType::MongoDb, Some("authSource=a")), Identity);
        let sql_server = |params| CertificateCheck::from_params(DatabaseType::SqlServer, params);
        assert_eq!(sql_server(None), Unchecked);
        assert_eq!(sql_server(Some("sqlserverAuth=windows")), Identity);
        // Switching TLS off must not turn a default check into "trust anyone".
        let windows = Some("sqlserverAuth=windows;hostNameInCertificate={a;b}");
        let off = CertificateCheck::remove(DatabaseType::SqlServer, windows);
        assert_eq!(off.as_deref(), Some("sqlserverAuth=windows&hostNameInCertificate={a;b}"));
    }

    #[test]
    fn certificate_files_reach_the_driver_under_its_own_names() {
        let files = ["/a b/ca.pem", "", "/k&y.pem"];
        let pg = with_certificate_files(DatabaseType::Postgres, Some("sslcert=/old&x=1"), files);
        assert_eq!(pg.as_deref(), Some("x=1&sslrootcert=/a%20b/ca.pem&sslkey=/k%26y.pem"));
        assert_eq!(with_certificate_files(DatabaseType::Postgres, pg.as_deref(), [""; 3]).as_deref(), Some("x=1"));
        assert_eq!(with_certificate_files(DatabaseType::Redis, None, files), None);
        let mongo = with_certificate_files(DatabaseType::MongoDb, None, ["/ca", "/both.pem", ""]);
        assert_eq!(mongo.as_deref(), Some("tlsCertificateKeyFile=/both.pem"));
    }
}
