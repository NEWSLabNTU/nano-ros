Editing a data file the `nros` CLI is built from, such as a JSON table, a TOML
name list or a C source it embeds, now marks the in-tree CLI as stale, so
`just setup-cli` rebuilds it. Before, only Rust sources and a few named files
were watched, and the CLI kept answering from the old content.
