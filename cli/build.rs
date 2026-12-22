//! Embed the Stories viewer so that an installed `whit` can start it anywhere.
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

// Build products, caches, tests and docs stay out of the binary.
const SKIP: [&str; 8] = [
    "target",
    "build",
    ".gradle",
    ".kotlin",
    "__pycache__",
    "local.properties",
    "README.md",
    ".gitignore",
];

fn collect(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if SKIP.contains(&name) || name.starts_with("test_") || name == ".DS_Store" {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            files.push(path.strip_prefix(root).unwrap().to_owned());
        }
    }
}

fn main() {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../stories");
    let root = root.canonicalize().expect("stories next to the CLI");
    let mut files = vec![];
    collect(&root, &root, &mut files);
    files.sort();
    let mut table = String::from("&[\n");
    for file in &files {
        let path = root.join(file);
        println!("cargo::rerun-if-changed={}", path.display());
        let executable = fs::metadata(&path).unwrap().permissions().mode() & 0o111 != 0;
        table += &format!(
            "    ({:?}, {executable}, include_bytes!({:?})),\n",
            file.to_str().unwrap(),
            path.to_str().unwrap()
        );
    }
    table.push(']');
    // Notice new files, except beside build products that change on every run.
    for dir in ["web", "ios", "android/app/src", "android/gradle"] {
        println!("cargo::rerun-if-changed={}", root.join(dir).display());
    }
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("stories.rs");
    fs::write(out, table).unwrap();
}
