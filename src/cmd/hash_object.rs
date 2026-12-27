use cogit::object::blob::Blob;
use std::fs;
use std::io;
use std::path::Path;

pub fn hash_object(path: &Path) -> io::Result<String> {
    let with_path =
        |err: io::Error| io::Error::new(err.kind(), format!("{}: {err}", path.display()));
    if !fs::symlink_metadata(path).map_err(with_path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a regular file: {}", path.display()),
        ));
    }
    let content = fs::read_to_string(path).map_err(with_path)?;
    Ok(hex::encode(Blob::new(content.into_bytes()).object_id()))
}
