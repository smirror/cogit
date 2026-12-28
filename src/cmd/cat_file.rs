use cogit::object::store::ObjectStore;
use cogit::object::{Object, ObjectId};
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
    let object = ObjectStore::new(repo.git_dir().join("objects")).read(object_id)?;
    match mode {
        CatFileMode::Type => Ok(format!("{}\n", object.kind()).into_bytes()),
        CatFileMode::Size => Ok(format!("{}\n", object.size()).into_bytes()),
        CatFileMode::Pretty => match object {
            Object::Blob(blob) => Ok(blob.content().to_vec()),
            Object::Tree(tree) => tree.listing(false),
            Object::Commit(commit) => Ok(commit.encode()),
        },
    }
}
