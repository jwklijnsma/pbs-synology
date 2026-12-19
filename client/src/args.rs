//! Tiny argument helper (`--name value`, `--name=value`, `--flag`).

use anyhow::{Result, bail};

pub struct Args {
    items: Vec<String>,
}

impl Args {
    pub fn new(items: &[String]) -> Self {
        Self { items: items.to_vec() }
    }

    /// Remove and return the value of `--name` (last one wins). Errors when the value is missing.
    pub fn value(&mut self, name: &str) -> Result<Option<String>> {
        let mut found = None;
        while let Some(v) = self.take_one(name)? {
            found = Some(v);
        }
        Ok(found)
    }

    /// All values of a repeatable option.
    pub fn values(&mut self, name: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        while let Some(v) = self.take_one(name)? {
            out.push(v);
        }
        Ok(out)
    }

    fn take_one(&mut self, name: &str) -> Result<Option<String>> {
        let eq = format!("{name}=");
        for i in 0..self.items.len() {
            if self.items[i] == name {
                if i + 1 >= self.items.len() {
                    bail!("{name} needs a value");
                }
                let v = self.items.remove(i + 1);
                self.items.remove(i);
                return Ok(Some(v));
            }
            if let Some(v) = self.items[i].strip_prefix(&eq) {
                let v = v.to_string();
                self.items.remove(i);
                return Ok(Some(v));
            }
        }
        Ok(None)
    }

    pub fn flag(&mut self, name: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|a| a != name);
        self.items.len() != before
    }

    /// Positional arguments left over; errors on unknown `--options`.
    pub fn rest(self) -> Result<Vec<String>> {
        if let Some(bad) = self.items.iter().find(|a| a.starts_with("--")) {
            bail!("unknown option {bad}");
        }
        Ok(self.items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Args {
        Args::new(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn values_and_flags() {
        let mut args = a(&["--host", "pbs", "--source=/a", "--source", "/b", "--yes", "pos"]);
        assert_eq!(args.value("--host").unwrap().as_deref(), Some("pbs"));
        assert_eq!(args.values("--source").unwrap(), vec!["/a", "/b"]);
        assert!(args.flag("--yes"));
        assert!(!args.flag("--yes"));
        assert_eq!(args.rest().unwrap(), vec!["pos"]);
    }

    #[test]
    fn missing_value_and_unknown_option() {
        assert!(a(&["--host"]).value("--host").is_err());
        assert!(a(&["--nope"]).rest().is_err());
    }
}
