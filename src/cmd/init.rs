use cogit::repository::{InitStatus, Repository};
use std::io;

pub fn init() -> io::Result<String> {
    let (repo, status) = Repository::init(".")?;
    let action = match status {
        InitStatus::Created => "Initialized",
        InitStatus::Reinitialized => "Reinitialized",
    };
    Ok(format!(
        "{action} cogit repository in {}",
        repo.git_dir().display()
    ))
}
