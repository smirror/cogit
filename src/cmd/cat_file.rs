use cogit::object::Object;
use cogit::repository::Repository;
use std::io;

#[derive(Clone, Copy)]
pub enum CatFileMode {
    Type,
    Size,
    Pretty,
}

pub fn cat_file(revision: &str, mode: CatFileMode) -> io::Result<Vec<u8>> {
    let (_, object) = Repository::discover(".")?.revision(revision)?;
    match mode {
        CatFileMode::Type => Ok(format!("{}\n", object.kind()).into_bytes()),
        CatFileMode::Size => Ok(format!("{}\n", object.size()).into_bytes()),
        CatFileMode::Pretty => match object {
            Object::Blob(blob) => Ok(blob.content().to_vec()),
            Object::Tree(tree) => tree.listing(false),
            Object::Commit(commit) => Ok(commit.encode()),
            Object::Tag(tag) => Ok(tag.encode()),
        },
    }
}
