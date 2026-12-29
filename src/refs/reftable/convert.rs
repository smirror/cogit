//! Translate a merged snapshot, retaining original update indices and the
//! complete log keys even for names no longer present in the ref section.
use super::*;
use crate::refs::convert::Mapping;

pub(in crate::refs) fn copy(map: &Mapping<'_>) -> io::Result<()> {
    let stack = Stack::read(map.source)?;
    let mut records = Records::new(map.target.hash_kind());
    // The codec also accepts native root pseudorefs. These are table keys,
    // not paths or object-derived names.
    let key = |name: String| {
        if name.starts_with("refs/") {
            map.name(&name)
        } else {
            Ok(name)
        }
    };
    for (name, (index, value)) in stack.records.refs {
        let value = match value.ok_or_else(changed)? {
            Value::Direct(tip, peeled) => Value::Direct(
                map.id(tip)?,
                peeled.map(|id| map.peeled(tip, id)).transpose()?,
            ),
            Value::Symbolic(target) => Value::Symbolic(map.name(&target)?),
        };
        if records
            .refs
            .insert(key(name)?, (index, Some(value)))
            .is_some()
        {
            return Err(invalid("duplicate converted reftable reference"));
        }
    }
    for ((name, index), log) in stack.records.logs {
        let mut log = log.ok_or_else(changed)?;
        log.old = map.log_id(log.old)?;
        log.new = map.log_id(log.new)?;
        if records
            .logs
            .insert((key(name)?, index), Some(log))
            .is_some()
        {
            return Err(invalid("duplicate converted reftable log key"));
        }
    }
    // A log that fit the textual API at 40 hex digits can overflow it at 64.
    // Check every distinct key range, even for logs without a current ref.
    check_logs(&records)?;
    let bytes = codec::encode(&records, stack.min, stack.max)?;
    Writer::acquire(map.target)?.publish(bytes, stack.min, stack.max, true)
}

fn check_logs(records: &Records) -> io::Result<()> {
    let mut previous = None;
    for (name, _) in records.logs.keys() {
        if previous != Some(name) {
            records.log(name)?;
            previous = Some(name);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn widening_an_entry_past_the_text_log_limit_is_rejected() {
        let mut records = Records::new(HashKind::Sha1);
        let mut log = Log {
            old: records.hash.zero(),
            new: records.hash.digest(b"test"),
            name: "A".into(),
            email: "a@b".into(),
            seconds: 1100000000,
            zone: 0,
            message: "m".repeat(16 * 1024 * 1024 - 130),
        };
        let key = ("HEAD".to_owned(), Reverse(1));
        records.logs.insert(key.clone(), Some(log.clone()));
        check_logs(&records).unwrap();
        records.hash = HashKind::Sha256;
        log.old = records.hash.zero();
        log.new = records.hash.digest(b"test");
        records.logs.insert(key, Some(log));
        assert!(check_logs(&records).is_err());
    }
}
