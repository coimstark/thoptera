@AGENTS.md

# Context compaction

When compacting, keep: the current ledger item and its next step, uncommitted file changes, decisions the owner made, commands run with their actual results, and anything unverified or blocked. Drop file contents, build logs and screenshots.

After compaction, reread `docs/thoptera/ledger.md` and `git status`, then continue the item in progress. Do not repeat completed work or the audit.
