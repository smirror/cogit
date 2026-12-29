use cogit::object::blob::Blob;
use cogit::object::id::ObjectId;
use cogit::repository::Repository;
use std::fs;
use std::io;
use std::path::Path;

pub fn hash_object(path: &Path, write: bool) -> io::Result<ObjectId> {
    let with_path =
        |err: io::Error| io::Error::new(err.kind(), format!("{}: {err}", path.display()));
    if !fs::symlink_metadata(path).map_err(with_path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a regular file: {}", path.display()),
        ));
    }

    let blob = Blob::new(fs::read(path).map_err(with_path)?);
    match Repository::discover(".") {
        Ok(repo) if write => repo.objects().write_blob(&blob),
        Ok(repo) => Ok(blob.object_id_for(repo.hash_kind())),
        Err(e) if !write && e.kind() == io::ErrorKind::NotFound => Ok(blob.object_id()),
        Err(e) => Err(e),
    }
}
