//! What rat says to other programs. With --json a command prints one document, and `format` names its form. Within a form, keys
//! may be added and none goes or changes its meaning. If one has to, the form gets another number.
use anyhow::Result;
use serde_json::Value;

/// `about` is an object. `form` is a name like `audit-1`.
pub fn say(form: &str, mut about: Value) -> Result<()> {
    about["format"] = format!("rat-{form}").into();
    println!("{}", serde_json::to_string_pretty(&about)?);
    Ok(())
}

/// An answer that isn't good: a proof or a test that fails, a hash that is another one. rat looked, and this is what it found.
#[derive(Debug)]
pub struct Found(pub String);

impl std::fmt::Display for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Found {}

/// End with an answer that isn't good.
macro_rules! found {
    ($($said:tt)*) => { return Err($crate::said::Found(format!($($said)*)).into()) };
}
pub(crate) use found;

/// How rat ends after an error. A command that answers a question gives 1 only for an answer, and 2 if it couldn't find one: the
/// den or the prover can't be reached, or time ran out. The others give 1 for all that goes wrong.
pub fn status(error: &anyhow::Error, asks: bool) -> i32 {
    if asks && !error.chain().any(|e| e.is::<Found>()) { 2 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn an_answer_and_none() {
        let bad = || -> Result<()> { found!("{} failed", 2) };
        let error = bad().context("in the tests of a").unwrap_err();
        assert_eq!((status(&error, true), status(&error, false), format!("{error:#}").as_str()), (1, 1, "in the tests of a: 2 failed"));
        let error = anyhow::anyhow!("Docker isn't running").context("no prover");
        assert_eq!((status(&error, true), status(&error, false)), (2, 1));
    }
}
