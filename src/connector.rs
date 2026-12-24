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
                let base = uncompressed_name(src);
                if !((src.ends_with(".csv") && !src.contains("://"))
                    || src.ends_with(".parquet")
                    || base.ends_with(".json")
                    || src.ends_with('/'))
                {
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
        let yaml = json!({"objects":{"Items":object},"purposes":{"local":{"reads":["Items.id"]}}});
        let o = load(&yaml.to_string()).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(
            Connector::validate("Items", &o.objects["Items"], true).is_ok(),
            shared,
            "{path}"
        );
    }
}
