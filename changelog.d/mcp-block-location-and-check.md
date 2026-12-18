### Added

- The MCP tool `check` scans for prompt injection by default. Set `checks` to `lint` or `injection` to run only one check.
- The MCP tool `inspect` gives source locations for blocks and headings. VS Code and Neovim use these locations to open a text file at a block.
- The MCP tool `edit` can limit a replacement to one block. Give its `address`, `expect_sha256` and `analysis_id`.
