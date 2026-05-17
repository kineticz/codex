use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_home_dir::find_codex_home;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::io::ErrorKind;
use std::io::Write;
use std::path::PathBuf;

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const PROVIDER_SECRETS_FILE_NAME: &str = "provider_credentials.json";
const PROVIDER_SECRETS_FILE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ProviderSecret {
    ApiKey { value: String },
    BearerToken { value: String },
}

#[derive(Debug, Clone)]
pub struct ProviderSecretStore {
    codex_home: AbsolutePathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
struct ProviderSecretsFile {
    version: u32,
    #[serde(default)]
    providers: BTreeMap<String, ProviderSecret>,
}

impl Default for ProviderSecretsFile {
    fn default() -> Self {
        Self {
            version: PROVIDER_SECRETS_FILE_VERSION,
            providers: BTreeMap::new(),
        }
    }
}

impl ProviderSecretStore {
    pub fn from_codex_home(codex_home: AbsolutePathBuf) -> Self {
        Self { codex_home }
    }

    pub fn in_default_codex_home() -> io::Result<Self> {
        Ok(Self::from_codex_home(find_codex_home()?))
    }

    pub fn path(&self) -> PathBuf {
        self.codex_home.as_path().join(PROVIDER_SECRETS_FILE_NAME)
    }

    pub fn get(&self, provider_id: &str) -> io::Result<Option<ProviderSecret>> {
        let file = self.read_file()?;
        Ok(file.providers.get(provider_id).cloned())
    }

    pub fn set(&self, provider_id: &str, secret: ProviderSecret) -> io::Result<()> {
        let provider_id = validate_provider_id(provider_id)?;
        let mut file = self.read_file()?;
        file.providers.insert(provider_id.to_string(), secret);
        self.write_file(&file)
    }

    pub fn delete(&self, provider_id: &str) -> io::Result<bool> {
        let provider_id = validate_provider_id(provider_id)?;
        let mut file = self.read_file()?;
        let removed = file.providers.remove(provider_id).is_some();
        if removed {
            self.write_file(&file)?;
        }
        Ok(removed)
    }

    fn read_file(&self) -> io::Result<ProviderSecretsFile> {
        let path = self.path();
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Ok(ProviderSecretsFile::default());
            }
            Err(err) => return Err(err),
        };

        serde_json::from_str(&contents).map_err(|err| {
            io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "failed to parse provider credential store {}: {err}",
                    path.display()
                ),
            )
        })
    }

    fn write_file(&self, file: &ProviderSecretsFile) -> io::Result<()> {
        fs::create_dir_all(self.codex_home.as_path())?;

        let path = self.path();
        let serialized = serde_json::to_vec_pretty(file).map_err(|err| {
            io::Error::new(
                ErrorKind::InvalidData,
                format!("failed to serialize provider credential store: {err}"),
            )
        })?;

        let mut options = OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);

        let mut handle = options.open(&path)?;
        handle.write_all(&serialized)?;
        handle.write_all(b"\n")?;
        handle.flush()?;

        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;

        Ok(())
    }
}

fn validate_provider_id(provider_id: &str) -> io::Result<&str> {
    if provider_id.trim().is_empty() {
        Err(io::Error::new(
            ErrorKind::InvalidInput,
            "provider_id must not be empty",
        ))
    } else {
        Ok(provider_id)
    }
}

#[cfg(test)]
mod tests {
    use super::ProviderSecret;
    use super::ProviderSecretStore;
    use codex_utils_absolute_path::AbsolutePathBuf;
    use pretty_assertions::assert_eq;
    use tempfile::TempDir;

    #[test]
    fn provider_secret_store_round_trips_api_keys() {
        let temp_dir = TempDir::new().expect("temp dir");
        let codex_home = AbsolutePathBuf::from_absolute_path(temp_dir.path().to_path_buf())
            .expect("absolute temp dir");
        let store = ProviderSecretStore::from_codex_home(codex_home);

        store
            .set(
                "deepseek",
                ProviderSecret::ApiKey {
                    value: "secret-key".to_string(),
                },
            )
            .expect("write provider secret");

        assert_eq!(
            store.get("deepseek").expect("read provider secret"),
            Some(ProviderSecret::ApiKey {
                value: "secret-key".to_string(),
            })
        );
    }

    #[test]
    fn provider_secret_store_delete_is_idempotent() {
        let temp_dir = TempDir::new().expect("temp dir");
        let codex_home = AbsolutePathBuf::from_absolute_path(temp_dir.path().to_path_buf())
            .expect("absolute temp dir");
        let store = ProviderSecretStore::from_codex_home(codex_home);

        store
            .set(
                "anthropic",
                ProviderSecret::BearerToken {
                    value: "bearer".to_string(),
                },
            )
            .expect("write provider secret");

        assert_eq!(store.delete("anthropic").expect("delete secret"), true);
        assert_eq!(store.delete("anthropic").expect("delete secret"), false);
        assert_eq!(store.get("anthropic").expect("read provider secret"), None);
    }
}
