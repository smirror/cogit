use cogit::repository::{InitStatus, Repository};
use std::io;

pub fn init(format: Option<cogit::repository::RefFormat>) -> io::Result<String> {
    let (repo, status) = Repository::init_with_format(".", format)?;
    let action = match status {
        InitStatus::Created => "Initialized",
        InitStatus::Reinitialized => "Reinitialized",
    };
    Ok(format!(
        "{action} cogit repository in {}",
        repo.git_dir().display()
    ))
}
