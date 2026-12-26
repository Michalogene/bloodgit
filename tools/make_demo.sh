#!/bin/sh
# Builds a disposable demo repository: make_demo.sh <folder>. Uses its own Git identity.
set -e
rm -rf "$1/ember" "$1/hub.git"; mkdir -p "$1/ember"; cd "$1/ember"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME="Ada Moreau" GIT_AUTHOR_EMAIL=ada@example.invalid GIT_COMMITTER_NAME="Ada Moreau" GIT_COMMITTER_EMAIL=ada@example.invalid
t=$(( $(date +%s) - 86400 * 9 ))
c() { t=$((t + 21000)); GIT_AUTHOR_DATE="$t +0000" GIT_COMMITTER_DATE="$t +0000" git commit -q "$@"; }
git init -q -b main; git config core.autocrlf false
mkdir -p src docs
cat > src/cache.rs <<'X'
use std::collections::HashMap;

/// Keeps recently used entries in memory.
pub struct Cache {
    entries: HashMap<String, Vec<u8>>,
    limit: usize,
}

impl Cache {
    pub fn new(limit: usize) -> Self {
        Cache { entries: HashMap::new(), limit }
    }

    pub fn get(&self, key: &str) -> Option<&Vec<u8>> {
        self.entries.get(key)
    }

    pub fn put(&mut self, key: &str, value: Vec<u8>) {
        if self.entries.len() >= self.limit {
            self.entries.clear();
        }
        self.entries.insert(key.to_string(), value);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_values() {
        let mut c = Cache::new(2);
        c.put("a", vec![1]);
        assert_eq!(c.get("a"), Some(&vec![1]));
    }
}
X
printf '# Ember\n\nA tiny key-value cache.\n' > README.md
printf 'pub mod cache;\n' > src/lib.rs
git add .; c -m "Start the cache crate"
printf '[package]\nname = "ember"\nversion = "0.1.0"\nedition = "2021"\n' > Cargo.toml; git add .; c -m "Add package manifest"
printf '# Usage\n\nCreate a cache with a limit.\n' > docs/usage.md; git add .; c -m "Document basic usage" -m "Explains the limit argument and what happens when the cache fills up." -m "- Covers new, get and put
- Leaves eviction for later
- Links back to the README"
git tag v0.1.0
git switch -q -c eviction; printf 'pub enum Policy { Clear, Oldest }\n' > src/policy.rs; git add .; c -m "Sketch eviction policies"
git switch -q main; printf 'target\n' > .gitignore; git add .; c -m "Ignore build output"
t=$((t+9000)); GIT_AUTHOR_DATE="$t +0000" GIT_COMMITTER_DATE="$t +0000" git merge -q --no-ff -m "Merge branch 'eviction'" eviction
git init -q --bare ../hub.git; git remote add origin ../hub.git; git push -q -u origin main eviction
printf '\nSee docs/usage.md.\n' >> README.md; git add .; c -m "Point the README at the docs"
# Uncommitted work to review.
python - <<'P'
p='src/cache.rs'; s=open(p).read()
s=s.replace("limit: usize,\n}","limit: usize,\n    hits: u64,\n}").replace("entries: HashMap::new(), limit }","entries: HashMap::with_capacity(limit), limit, hits: 0 }")
s=s.replace('''        if self.entries.len() >= self.limit {
            self.entries.clear();
        }''','''        // Drop one entry instead of all of them.
        while self.entries.len() >= self.limit {
            let Some(oldest) = self.entries.keys().next().cloned() else { break };
            self.entries.remove(&oldest);
        }''').replace("vec![1]);\n        assert_eq!(c.get(\"a\"), Some(&vec![1]));","vec![1, 2]);\n        assert_eq!(c.get(\"a\"), Some(&vec![1, 2]));")
open(p,'w',newline='\n').write(s)
P
printf 'edition = "2021"\n' > /dev/null; sed -i 's/0.1.0/0.2.0/' Cargo.toml; git add Cargo.toml
printf '# Changelog\n\n## 0.2.0\n\n- Evict one entry at a time\n' > CHANGELOG.md
rm docs/usage.md
