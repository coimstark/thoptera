# Privacy

Thoptera has no account, no telemetry and no automatic updates. It sends nothing to its developers.

It opens a network connection only for what you ask it to do:

- to the databases, SSH servers and proxies of the connections you set up,
- to the AI provider you configured, when you use the assistant. Your question, the schema and results
  the assistant reads go to that provider under its own terms,
- to the plugin repositories, when you open the plugin catalogue, and to whatever a plugin that you
  installed contacts.

Connections, query history, saved queries and backup schedules stay in the profile on your computer.
Saved passwords are encrypted there, with a key that is kept in the same folder and that only your user
account can read. A master password, if you set one, encrypts that key. A password that you choose not to
save is kept in memory only. [What this protects](../security.md#saved-secrets).
