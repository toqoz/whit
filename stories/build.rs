//! Embed both apps and the smoke test, so that an installed `whit` can build
//! and start them anywhere.
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

// Build products and caches stay out of the binary.
const SKIP: [&str; 6] = [
    "build",
    ".gradle",
    ".kotlin",
    "local.properties",
    ".gitignore",
    ".DS_Store",
];

fn collect(root: &Path, path: &Path, files: &mut Vec<PathBuf>) {
    let name = path.file_name().unwrap().to_str().unwrap();
    if SKIP.contains(&name) {
        return;
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            collect(root, &entry.unwrap().path(), files);
        }
    } else {
        files.push(path.strip_prefix(root).unwrap().to_owned());
    }
}

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut files = vec![];
    for source in ["ios", "android", "smoke.mjs"] {
        collect(&root, &root.join(source), &mut files);
    }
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
    // Notice new files, except beside Gradle's build products.
    for dir in ["ios", "android/app/src", "android/gradle", "android/sample"] {
        println!("cargo::rerun-if-changed={}", root.join(dir).display());
    }
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("sources.rs");
    fs::write(out, table).unwrap();
}
