use cogit::repository::{InitStatus, Repository};
use std::io;

pub fn init(
    format: Option<cogit::repository::RefFormat>,
    hash: Option<cogit::object::HashKind>,
) -> io::Result<String> {
    let (repo, status) = Repository::init_with_formats(".", format, hash)?;
    let action = match status {
        InitStatus::Created => "Initialized",
        InitStatus::Reinitialized => "Reinitialized",
    };
    Ok(format!(
        "{action} cogit repository in {}",
        repo.git_dir().display()
    ))
}
