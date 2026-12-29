//! Internal kernel only: same input workload, independent loose writes.
//! Run via generation.py, not a command on a user's repository.
use cogit::{repository::Repository, work};
use std::io;
use std::time::Instant;

fn main() -> io::Result<()> {
    let repo = Repository::discover(".")?;
    let count: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let workers: usize = std::env::args().nth(2).unwrap().parse().unwrap();
    let paths: Vec<_> = (0..count).map(|i| format!("f{i}")).collect();
    let read_write = |paths: &[String]| -> io::Result<()> {
        let store = repo.objects();
        for path in paths {
            let (tracked, blob) = work::file(&repo, path.as_bytes())?.unwrap();
            assert_eq!(store.write_blob(&blob)?, tracked.id);
        }
        Ok(())
    };
    let start = Instant::now();
    if workers == 1 {
        read_write(&paths)?;
    } else {
        std::thread::scope(|s| -> io::Result<()> {
            let mut jobs = Vec::new();
            for chunk in paths.chunks(count.div_ceil(workers)) {
                jobs.push(s.spawn(move || read_write(chunk)));
            }
            for job in jobs {
                job.join().unwrap()?;
            }
            Ok(())
        })?;
    }
    println!("{}", start.elapsed().as_nanos());
    Ok(())
}
