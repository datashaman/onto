//! Dispatch for ontology source paths. Adapters still validate their own locators.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connector {
    File,
    S3,
    Postgres,
    Relational,
    Sheet,
    Rest,
}

impl Connector {
    pub fn of(path: &str) -> Self {
        if sheet::matches(path) {
            Self::Sheet
        } else if relational::matches(path) {
            Self::Relational
        } else if path.starts_with("rest:") {
            Self::Rest
        } else if path.starts_with("postgres://") || path.starts_with("postgresql://") {
            Self::Postgres
        } else if path.starts_with("s3://") {
            Self::S3
        } else {
            Self::File
        }
    }

    pub fn typed(self) -> bool {
        matches!(self, Self::Sheet | Self::Rest)
    }

    pub fn database(self) -> bool {
        matches!(self, Self::Postgres | Self::Relational)
    }

    pub fn shared(self) -> bool {
        matches!(self, Self::File | Self::S3 | Self::Postgres)
    }

    pub fn validate(name: &str, ob: &Object, shared: bool) -> Result<()> {
        let kind = ob.source.as_deref().map(Self::of);
        if !kind.is_some_and(Self::typed) && ob.properties.values().any(|p| p.r#type.is_some()) {
            return Err(format!("{name}: type requires a spreadsheet or REST source").into());
        }
        let (Some(src), Some(connector)) = (ob.source.as_deref(), kind) else {
            return Ok(());
        };
        if !connector.shared() && (shared || ob.format.is_some()) {
            return Err(format!("{name}: use a local project without format").into());
        }
        match connector {
            Self::Sheet | Self::Rest => {
                if ob.tenant_key.is_some() {
                    return Err(format!("{name}: use a local source without tenant").into());
                }
                if connector == Self::Sheet {
                    sheet::source(src)?;
                }
                typed::schema(ob)?;
            }
            Self::Relational => {
                relational::source(src)?;
            }
            Self::Postgres => {
                postgres::source(src)?;
            }
            Self::File | Self::S3 => {
                if connector == Self::File && src.contains("://") && !src.starts_with("file://") {
                    return Err(format!("{name}: unsupported source scheme").into());
                }
                if src.contains("://")
                    && (src.contains(['?', '#']) || src.chars().any(char::is_control))
                {
                    return Err(format!("{name}: source URLs cannot contain queries, fragments or control characters").into());
                }
                if let Some(path) = src.strip_prefix("s3://")
                    && !path.split_once('/').is_some_and(|(bucket, _)| {
                        !bucket.is_empty()
                            && bucket
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
                    })
                {
                    return Err(
                        format!("{name}: expected s3://bucket/path without credentials").into(),
                    );
                }
                let base = uncompressed_name(src);
                if !((src.ends_with(".csv") && !src.contains("://"))
                    || src.ends_with(".parquet")
                    || base.ends_with(".json")
                    || src.ends_with('/'))
                {
                    if src.contains("://") {
                        return Err(format!("{name}: unsupported source URL format").into());
                    }
                    return Err(format!("{name}: source {src:?} must be a .csv, .parquet, .json, .json.gz or .json.zst file, or a folder ending in /").into());
                }
            }
        }
        Ok(())
    }
}

#[test]
fn source_contract() {
    use Connector::*;
    for (path, expected, typed, database, shared) in [
        ("data/items.csv", File, false, false, true),
        ("data/items.json.gz", File, false, false, true),
        ("s3://bucket/items/", S3, false, false, true),
        ("postgres://crm/public/items", Postgres, false, true, true),
        ("sqlite://./db#items", Relational, false, true, false),
        ("mysql://crm/sales/items", Relational, false, true, false),
        ("mariadb://crm/sales/items", Relational, false, true, false),
        ("xlsx://./items.xlsx#Items", Sheet, true, false, false),
        ("sheets://crm/0", Sheet, true, false, false),
        ("rest://crm", Rest, true, false, false),
    ] {
        let kind = Connector::of(path);
        assert_eq!(
            (kind, kind.typed(), kind.database(), kind.shared()),
            (expected, typed, database, shared),
            "{path}"
        );
        let mut object = json!({"source":path, "key":"id","properties":{"id":{}}});
        if typed {
            object["properties"]["id"] = json!({"type":"text"});
        }
        if kind == Rest {
            object["http"] = json!({"auth":"bearer","items":"data","cursor":{"param":"after","next":"next_cursor"}});
        }
        let mut yaml =
            json!({"objects":{"Items":object},"purposes":{"local":{"reads":["Items.id"]}}});
        let o = load(&yaml.to_string()).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(
            Connector::validate("Items", &o.objects["Items"], true).is_ok(),
            shared,
            "{path}"
        );
        let item = &mut yaml["objects"]["Items"];
        if typed {
            item["properties"]["id"] = json!({});
        } else {
            item["properties"]["id"] = json!({"type":"text"});
        }
        assert!(
            load(&yaml.to_string()).is_err(),
            "invalid type contract for {path}"
        );
    }
}

#[test]
fn invalid_locators_fail_offline() {
    for path in [
        "https://sentinel@host/items.json",
        "unknown://sentinel/table/",
        "s3:///items.parquet",
        "s3://bucket/items.json?X-Amz-Signature=sentinel",
        "s3://bucket/items.json?token=sentinel.json",
        "s3://bucket/items#sentinel.parquet",
        "s3://bad bucket/items.json",
        "s3://bucket/sentinel.txt",
        "s3://sentinel@bucket/items.json",
        "s3://bucket/items.csv",
        "postgres://sentinel@crm/public/items",
        "sqlite://./../db#items",
        "mysql://crm/mysql/items",
        "mariadb://crm/sales",
        "xlsx://./../items.xlsx#Items",
        "sheets://crm/not_a_number",
        "rest://crm/extra",
        "rest://crm",
    ] {
        let mut item = json!({"source":path,"key":"id","properties":{"id":{}}});
        if Connector::of(path).typed() {
            item["properties"]["id"] = json!({"type":"text"});
        }
        if path == "rest://crm/extra" {
            item["http"] = json!({"auth":"none"});
        }
        let yaml = json!({"objects":{"Items":item},"purposes":{"local":{"reads":["Items.id"]}}});
        let error = load(&yaml.to_string())
            .err()
            .unwrap_or_else(|| panic!("accepted {path}"));
        assert!(!error.to_string().contains("sentinel"));
    }
}
