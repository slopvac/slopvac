//! Exact-byte goldens of the canonical inputs behind the interpreter identity, the environment
//! digest and the store key. Stored trust records and existing store keys depend on these bytes,
//! so the goldens were printed by the `json!` code that built the inputs before they became typed
//! (slopvac-8l4.21.47). Never edit a golden to match a new output: a change here makes every
//! existing environment unreachable and every Python plugin untrusted.

use super::*;

/// A record with every optional the inputs read left `null`: no cache tag, a directory and a link
/// without a sha256, and a file without a link target.
const RECORD_NULLS: &str = r#"{
    "schema_version": 1,
    "tree": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
    "python": "3.13",
    "lock": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
    "interpreter": {
        "files": [
            {"path": "/opt/python/bin/python3.13", "size": 18000, "mtime": [1700000000, 5],
             "sha256": "3333333333333333333333333333333333333333333333333333333333333333"}
        ],
        "version": "3.13.1",
        "hexversion": 51183088,
        "implementation": "cpython",
        "cache_tag": null,
        "platform": "linux",
        "machine": "x86_64"
    },
    "entries": [
        {"path": "bin", "kind": "dir"},
        {"path": "bin/python", "kind": "link", "target": "/opt/python/bin/python3.13"},
        {"path": "lib/site.py", "kind": "file", "size": 42, "mtime": [1700000001, 7],
         "exec": true,
         "sha256": "4444444444444444444444444444444444444444444444444444444444444444"}
    ]
}"#;

/// A record with every optional the identity reads populated, and two interpreter files.
const RECORD_POPULATED: &str = r#"{
    "schema_version": 1,
    "tree": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
    "python": ">=3.12",
    "lock": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
    "interpreter": {
        "files": [
            {"path": "/opt/python/bin/python3.12", "size": 17000, "mtime": [1700000000, 0],
             "sha256": "5555555555555555555555555555555555555555555555555555555555555555"},
            {"path": "/opt/python/lib/libpython3.12.so", "size": 9000, "mtime": [1700000002, 1],
             "sha256": "6666666666666666666666666666666666666666666666666666666666666666"}
        ],
        "version": "3.12.8",
        "hexversion": 51120368,
        "implementation": "cpython",
        "cache_tag": "cpython-312",
        "platform": "darwin",
        "machine": "arm64"
    },
    "entries": []
}"#;

/// The interpreter identity of [`RECORD_NULLS`], which is its canonical input as it stands.
const IDENTITY_NULLS: &str = r#"{"cache_tag":null,"files":[["/opt/python/bin/python3.13",18000,"3333333333333333333333333333333333333333333333333333333333333333"]],"hexversion":51183088,"implementation":"cpython","machine":"x86_64","platform":"linux","version":"3.13.1"}"#;

/// The interpreter identity of [`RECORD_POPULATED`].
const IDENTITY_POPULATED: &str = r#"{"cache_tag":"cpython-312","files":[["/opt/python/bin/python3.12",17000,"5555555555555555555555555555555555555555555555555555555555555555"],["/opt/python/lib/libpython3.12.so",9000,"6666666666666666666666666666666666666666666666666666666666666666"]],"hexversion":51120368,"implementation":"cpython","machine":"arm64","platform":"darwin","version":"3.12.8"}"#;

/// The canonical input of the environment digest of [`RECORD_NULLS`].
const ENVIRONMENT_NULLS: &str = r#"{"listing":[["bin","dir",0,false,null,null],["bin/python","link",0,false,null,"/opt/python/bin/python3.13"],["lib/site.py","file",42,true,"4444444444444444444444444444444444444444444444444444444444444444",null]],"lock":"sha256:2222222222222222222222222222222222222222222222222222222222222222","python":"3.13"}"#;

/// The canonical input of the store key for the tree of [`RECORD_NULLS`] and `3.13`.
const STORE_KEY: &str = r#"{"python":"3.13","tree":"sha256:1111111111111111111111111111111111111111111111111111111111111111"}"#;

fn env_of(record: &str) -> ManagedEnv {
    ManagedEnv {
        root: PathBuf::new(),
        record: serde_json::from_str(record).expect("the record fixture parses"),
        project: PathBuf::new(),
        canonical_project: ProjectRoot::Unresolved,
    }
}

#[test]
fn the_interpreter_identity_keeps_its_bytes() {
    assert_eq!(
        [
            env_of(RECORD_NULLS).interpreter_identity(),
            env_of(RECORD_POPULATED).interpreter_identity(),
        ],
        [IDENTITY_NULLS, IDENTITY_POPULATED],
    );
}

#[test]
fn the_environment_digest_keeps_its_input_bytes() {
    assert_eq!(
        env_of(RECORD_NULLS).environment_digest(),
        Digest::of(ENVIRONMENT_NULLS.as_bytes()),
    );
}

#[test]
fn the_store_key_keeps_its_input_bytes() {
    let tree = TreeHash::parse(&format!("sha256:{}", "11".repeat(32))).expect("a tree hash");
    assert_eq!(
        EnvStore::key(&tree, "3.13"),
        Digest::of(STORE_KEY.as_bytes()).hex(),
    );
}
