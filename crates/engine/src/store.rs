use std::{
    fs, io,
    path::{Path, PathBuf},
};

use boltyard_core::{Error, NetworkSpec, Result, validate_name};

use crate::files::{Lock, replace};

/// Network specs on disk, one TOML file each.
pub struct Store {
    dir: PathBuf,
    /// Held while a file is read and replaced.
    lock: Lock,
}

fn io_err(path: &Path) -> impl Fn(io::Error) -> Error {
    let context = path.display().to_string();
    move |source| Error::Io {
        context: context.clone(),
        source,
    }
}

impl Store {
    pub fn open(home: &Path) -> Result<Self> {
        let dir = home.join("networks");
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        Ok(Self {
            dir,
            lock: Lock::new(home, "networks"),
        })
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        validate_name(name)?;
        Ok(self.dir.join(format!("{name}.toml")))
    }

    pub fn list(&self) -> Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.dir).map_err(io_err(&self.dir))? {
            let path = entry.map_err(io_err(&self.dir))?.path();
            if path.extension().is_some_and(|e| e == "toml") {
                names.extend(path.file_stem().and_then(|s| s.to_str()).map(String::from));
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn load(&self, name: &str) -> Result<NetworkSpec> {
        let path = self.path(name)?;
        let unusable = |problem: String| Error::invalid(format!("{}: {problem}", path.display()));
        match fs::read_to_string(&path) {
            Ok(text) => {
                let spec = NetworkSpec::from_toml(&text).map_err(|e| unusable(e.to_string()))?;
                // Containers go by the name inside, so a copied file would control the original.
                if spec.name != name {
                    return Err(unusable(format!(
                        "the network is called `{}` inside this file, which must be `{name}` too",
                        spec.name
                    )));
                }
                Ok(spec)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Error::NotFound {
                what: "network",
                name: name.into(),
            }),
            Err(e) => Err(io_err(&path)(e)),
        }
    }

    pub fn create(&self, spec: &NetworkSpec) -> Result<()> {
        spec.validate()?;
        let _held = self.lock.hold()?;
        if self.path(&spec.name)?.exists() {
            return Err(Error::invalid(format!(
                "network `{}` already exists",
                spec.name
            )));
        }
        self.save(spec)
    }

    /// Changes what is on disk right now. On error nothing changes.
    ///
    /// Anything that takes time has to happen before or after, never between loading and saving,
    /// or it would undo what others changed in the meantime.
    pub fn update(
        &self,
        name: &str,
        change: impl FnOnce(&mut NetworkSpec) -> Result<()>,
    ) -> Result<()> {
        let _held = self.lock.hold()?;
        let mut spec = self.load(name)?;
        change(&mut spec)?;
        self.save(&spec)
    }

    fn save(&self, spec: &NetworkSpec) -> Result<()> {
        spec.validate()?;
        let path = self.path(&spec.name)?;
        replace(&path, &spec.to_toml()?).map_err(io_err(&path))
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        let path = self.path(name)?;
        let _held = self.lock.hold()?;
        fs::remove_file(&path).map_err(io_err(&path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boltyard_core::{NodeKind, NodeSpec};

    #[test]
    fn saves_lists_and_deletes() {
        let home = std::env::temp_dir().join(format!("boltyard-store-{}", std::process::id()));
        let store = Store::open(&home).unwrap();
        let nodes = vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind)];
        let spec = NetworkSpec {
            name: "demo".into(),
            mine_every: None,
            payments: None,
            nodes,
        };

        store.create(&spec).unwrap();
        assert!(matches!(store.create(&spec), Err(Error::Invalid(_))));
        assert_eq!(store.list().unwrap(), ["demo"]);
        assert_eq!(store.load("demo").unwrap(), spec);
        assert!(matches!(store.load("../demo"), Err(Error::Invalid(_))));

        let rejected = store.update("demo", |s| {
            s.nodes.clear();
            Ok(())
        });
        assert!(matches!(rejected, Err(Error::Invalid(_))));
        assert_eq!(store.load("demo").unwrap(), spec);

        // A copy made by hand must not lead to the original's containers.
        let networks = home.join("networks");
        fs::copy(networks.join("demo.toml"), networks.join("copy.toml")).unwrap();
        let error = store.load("copy").unwrap_err().to_string();
        assert!(
            error.contains("copy.toml") && error.contains("`demo`"),
            "{error}"
        );
        fs::remove_file(networks.join("copy.toml")).unwrap();

        // Another program has a store of its own.
        let add = |name: String| {
            let other = Store::open(&home).unwrap();
            other.update("demo", |s| s.add(NodeSpec::new(name, NodeKind::Lnd)))
        };
        std::thread::scope(|scope| {
            for i in 0..16 {
                scope.spawn(move || add(format!("n{i}")).unwrap());
            }
        });
        assert_eq!(store.load("demo").unwrap().nodes.len(), 17);

        store.delete("demo").unwrap();
        assert!(matches!(store.load("demo"), Err(Error::NotFound { .. })));
        fs::remove_dir_all(home).unwrap();
    }
}
