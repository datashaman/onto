use super::*;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};
use tempfile::{NamedTempFile, TempDir};

const ROOT: &str = ".onto/versions";
const READER: &str = env!("CARGO_PKG_VERSION");

#[derive(serde::Serialize, Deserialize, PartialEq)]
struct InputFile {
    digest: String,
    modified: SystemTime,
}

#[derive(serde::Serialize, Deserialize)]
pub(super) struct Manifest {
    reader: String,
    project: String,
    revision: String,
    objects: Value,
    files: BTreeMap<PathBuf, InputFile>,
    schemas: BTreeMap<String, String>,
    keys: BTreeSet<String>,
    retired: BTreeSet<String>,
}

fn safe(path: &Path) -> Result<()> {
    let mut current = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => continue,
            // audit.log is excluded for projects that still hold one from before audits moved into the edit store.
            Component::Normal(name) if name != ".onto" && name != "audit.log" => current.push(name),
            _ => return Err("unsafe snapshot path".into()),
        }
        if current.symlink_metadata()?.is_symlink() {
            return Err("symlink in snapshot path".into());
        }
    }
    if current.as_os_str().is_empty() {
        return Err("empty source path".into());
    }
    Ok(())
}

fn visit(path: &Path, files: &mut BTreeMap<PathBuf, u64>) -> Result<()> {
    safe(path)?;
    let meta = path.metadata()?;
    if meta.is_file() {
        files.insert(path.to_owned(), meta.len());
    } else if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if !entry.file_name().to_string_lossy().starts_with(['.', '_']) {
                visit(&entry.path(), files)?
            }
        }
    } else {
        return Err("unsupported snapshot input".into());
    }
    Ok(())
}

pub(super) fn inputs(o: &Ontology) -> Result<BTreeMap<PathBuf, u64>> {
    let mut files = BTreeMap::new();
    for ob in o.objects.values() {
        if let Some(src) = &ob.source {
            if let Some(file) = sheet::file(src) {
                let f = sheet::open_file(Path::new("."), file)?;
                files.insert(file.into(), f.metadata()?.len());
                continue;
            }
            if src.contains("://") || src.contains(['*', '?', '[', ']']) {
                return Err("snapshots require local files".into());
            }
            visit(Path::new(src), &mut files)?;
        }
    }
    if files.is_empty() {
        return Err("no local inputs".into());
    }
    Ok(files)
}

fn digest(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    use std::io::Read;
    let mut f = File::open(path)?;
    let mut buf = vec![0; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn blob(id: &str) -> Result<PathBuf> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid digest".into());
    }
    Ok(Path::new(ROOT).join(id))
}

fn persist(mut tmp: NamedTempFile, id: &str) -> Result<()> {
    let path = blob(id)?;
    if path.try_exists()? {
        if !path.symlink_metadata()?.is_file() || digest(&path)? != id {
            return Err("corrupt snapshot file".into());
        }
    } else {
        tmp.as_file_mut().set_permissions(fs::Permissions::from_mode(0o400))?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn project() -> Result<String> {
    for path in [".onto", ROOT] {
        if !fs::symlink_metadata(path)?.is_dir() {
            return Err("unsafe snapshot store".into());
        }
    }
    let path = Path::new(ROOT).join("project");
    if !path.symlink_metadata()?.is_file() {
        return Err("invalid project identity".into());
    }
    Ok(uuid::Uuid::parse_str(&fs::read_to_string(path)?)?.to_string())
}

fn definitions(o: &Ontology) -> Result<(Ontology, Value)> {
    let yaml = fs::read_to_string("ontology.yaml")?;
    if hash(yaml.as_bytes()) != o.revision {
        return Err("ontology changed, restart Onto".into());
    }
    let mut def: Value = serde_norway::from_str(&yaml)?;
    let current=load(&yaml)?;
    for (name,ob) in &current.objects {
        if ob.sql_file.is_some(){
            if o.objects[name].sql!=ob.sql {return Err("SQL changed, restart Onto".into())}
            def["objects"][name]["sql_digest"]=json!(hash(ob.sql.as_ref().unwrap().as_bytes()));
        }
    }
    Ok((current, def["objects"].take()))
}

pub(super) fn manifest(id: &str) -> Result<Manifest> {
    let path = blob(id)?;
    if !path.symlink_metadata()?.is_file() {
        return Err("invalid snapshot".into());
    }
    let data = fs::read(path)?;
    if hash(&data) != id {
        return Err("manifest digest mismatch".into());
    }
    let m: Manifest = serde_json::from_slice(&data)?;
    if !matches!(m.reader.as_str(), READER | "0.13.0" | "0.14.0" | "0.15.0" | "0.16.0" | "0.17.0" | "0.18.0" | "0.19.0" | "0.20.0" | "0.21.0" | "0.22.0" | "0.23.0" | "0.24.0" | "0.25.0" | "0.26.0" | "0.27.0" | "0.28.0" | "0.29.0" | "1.0.0" | "1.1.0" | "1.2.0" | "1.3.0" | "1.4.0" | "1.5.0" | "1.6.0" | "1.7.0" | "1.8.0" | "1.9.0" | "1.10.0" | "1.11.0" | "1.12.0" | "1.13.0" | "1.14.0" | "1.15.0" | "1.16.0" | "1.17.0" | "1.18.0" | "1.19.0" | "1.20.0" | "1.21.0" | "1.22.0" | "1.23.0" | "1.24.0" | "1.25.0" | "1.26.0" | "1.27.0" | "1.28.0" | "1.29.0" | "1.30.0" | "1.31.0" | "1.32.0" | "1.33.0" | "1.34.0" | "1.35.0" | "1.36.0" | "1.37.0" | "1.38.0" | "1.39.0" | "1.40.0" | "1.41.0" | "1.42.0" | "1.43.0" | "1.44.0" | "1.45.0" | "1.46.0" | "1.47.0") || m.project != project()? {
        return Err("incompatible reader or project".into());
    }
    Ok(m)
}

impl Manifest {
    pub(super) fn matches(&self, o: &Ontology) -> Result<bool> {
        if self.revision != o.revision
            || hash(&fs::read("ontology.yaml")?) != self.revision
            || o.objects.values().any(|ob|ob.sql_file.is_some()) && definitions(o)?.1 != self.objects
            || !inputs(o)?.keys().eq(self.files.keys())
        {
            return Ok(false);
        }
        for (path, file) in &self.files {
            if digest(path)? != file.digest
                || digest(&blob(&file.digest)?)? != file.digest
                || path.metadata()?.modified()? != file.modified
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn restore(&self, o: &Ontology) -> Result<(Ontology, TempDir)> {
        let (mut captured, objects) = definitions(o)?;
        if self.objects != objects {
            return Err("object definitions changed".into());
        }
        let dir = tempfile::tempdir_in(ROOT)?;
        for (p, f) in &self.files {
            if p.components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            {
                return Err("invalid snapshot path".into());
            }
            let path = dir.path().join(p);
            let src = blob(&f.digest)?;
            if !src.symlink_metadata()?.is_file() {
                return Err("invalid snapshot file".into());
            }
            fs::create_dir_all(path.parent().ok_or("invalid path")?)?;
            let mut out = File::create_new(&path)?;
            std::io::copy(&mut File::open(src)?, &mut out)?;
            out.set_modified(f.modified)?;
            if digest(&path)? != f.digest {
                return Err("snapshot digest mismatch".into());
            }
        }
        for ob in captured.objects.values_mut() {
            if let Some(src) = &mut ob.source {
                if sheet::file(src).is_some() {
                    ob.snapshot_root = Some(dir.path().to_owned());
                } else {
                    *src = format!("{}/{}", dir.path().display(), src);
                }
            }
        }
        Ok((captured, dir))
    }
}

pub(super) async fn capture(
    o: &Ontology,
    pool: &Store,
    previous: Option<&str>,
    store: &str,
    edited: Vec<(String, String)>,
) -> Result<(String, String)> {
    let files = inputs(o)?;
    let (_, objects) = definitions(o)?;
    if o.objects.values().any(|ob| ob.source.as_deref().and_then(sheet::file).is_some()) {
        eprintln!("Private snapshots include entire workbooks, including hidden and unselected tabs and cells.");
    }
    eprintln!("Capturing {} bytes in {ROOT}", files.values().sum::<u64>());
    if !Path::new(".onto").try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(".onto")?;
    }
    if !fs::symlink_metadata(".onto")?.is_dir() {
        return Err("unsafe project state".into());
    }
    if previous.is_none() {
        if !Path::new(ROOT).try_exists()? {
            fs::DirBuilder::new().mode(0o700).create(ROOT)?;
        }
        if !fs::symlink_metadata(ROOT)?.is_dir() {
            return Err("unsafe snapshot store".into());
        }
        fs::set_permissions(ROOT, fs::Permissions::from_mode(0o700))?;
        let path = Path::new(ROOT).join("project");
        if !path.try_exists()? {
            let mut tmp = NamedTempFile::new_in(ROOT)?;
            tmp.write_all(store.as_bytes())?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(path)?;
        }
    }
    if project()? != store {
        return Err("project or edit store mismatch".into());
    }
    let mut m = Manifest {
        project: project()?,
        reader: READER.into(),
        revision: o.revision.clone(),
        objects,
        files: BTreeMap::new(),
        schemas: BTreeMap::new(),
        keys: BTreeSet::new(),
        retired: BTreeSet::new(),
    };
    for (path, _) in files {
        let modified = path.metadata()?.modified()?;
        m.files.insert(
            path.clone(),
            InputFile {
                digest: digest(&path)?,
                modified,
            },
        );
    }
    for (path, file) in &m.files {
        safe(path)?;
        let mut tmp = NamedTempFile::new_in(ROOT)?;
        std::io::copy(&mut File::open(path)?, &mut tmp)?;
        let id = digest(tmp.path())?;
        if id != file.digest {
            return Err("input changed during capture".into());
        }
        persist(tmp, &id)?;
    }
    let (copy, _dir) = m.restore(o)?;
    for (name, df) in build_objects(
        &copy,
        Some(&Store::Replay(Box::new(pool.clone()), 0)),
        &mut BTreeMap::new(),
    )
    .await?
    {
        let ob = &copy.objects[name];
        m.schemas.insert(name.clone(), df.schema().inner().to_string());
        if ob.source.is_none() {
            continue;
        }
        let keys = df
            .select([cast(Expr::Column(Column::from_name(&ob.key)), DataType::Utf8)])?
            .collect()
            .await?;
        for batch in keys {
            for key in batch.column(0).as_string::<i32>().iter() {
                let key = key.filter(|s| !s.trim().is_empty()).ok_or("missing record key")?;
                if !m.keys.insert(hash(format!("{name}:{key}").as_bytes())) {
                    return Err("ambiguous record key".into());
                }
            }
        }
    }
    if let Some(id) = previous {
        let old = manifest(id)?;
        if old.schemas != m.schemas
            || old
                .objects
                .as_object()
                .ok_or("invalid definitions")?
                .iter()
                .any(|(n, v)| v["key"] != m.objects[n]["key"] || v["source"] != m.objects[n]["source"])
        {
            return Err("incompatible schema, source or key".into());
        }
        if !old.retired.is_disjoint(&m.keys) {
            return Err("retired key reused".into());
        }
        m.retired = old.retired;
        m.retired.extend(old.keys.difference(&m.keys).cloned());
    }
    for (object, key) in edited {
        let id = hash(format!("{object}:{key}").as_bytes());
        if !m.keys.contains(&id) {
            m.retired.insert(id);
        }
    }
    if !m.matches(o)? {
        return Err("inputs changed during capture".into());
    }
    let data = serde_json::to_vec(&m)?;
    let id = hash(&data);
    let mut tmp = NamedTempFile::new_in(ROOT)?;
    tmp.write_all(&data)?;
    persist(tmp, &id)?;
    File::open(ROOT)?.sync_all()?;
    Ok((id, serde_json::to_string(&m.retired)?))
}
