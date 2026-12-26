# Security

Report a security problem [privately](https://github.com/coimstark/thoptera/security/advisories/new), not in an issue. Say which version or commit, which system and database, and how to reproduce it with invented data. Leave out passwords and connection details.

Fixes go to `main` and into the next release. Only the newest version gets them.

A problem in a database driver, stored connections or anything else of the engine usually affects [DBX](https://github.com/t8y2/dbx/security) too. Report it to both, or only here and we pass it on. Problems of the Tibero client belong to [tibero-rs](https://github.com/coimstark/tibero-rs/security).

What the app protects, and what it does not, is in [`docs/security.md`](docs/security.md).
