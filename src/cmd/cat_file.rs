use cogit::object::id::ObjectId;
use cogit::object::store::ObjectStore;
use cogit::repository::Repository;
use std::io;

#[derive(Clone, Copy)]
pub enum CatFileMode {
    Type,
    Size,
    Pretty,
}

pub fn cat_file(object_id: &ObjectId, mode: CatFileMode) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let blob = ObjectStore::new(repo.git_dir().join("objects")).read_blob(object_id)?;
    match mode {
        CatFileMode::Type => Ok(b"blob\n".to_vec()),
        CatFileMode::Size => Ok(format!("{}\n", blob.size()).into_bytes()),
        CatFileMode::Pretty => Ok(blob.content().to_vec()),
    }
}
