# weavon.nvim

This plugin brings Weavon into Neovim. You can convert the buffer to more than 10 formats, write a PDF with no TeX installed, see lint findings as native diagnostics, format Markdown, and write a redline of two versions of a document.

You can also find text that tells an AI model what to do, build a project, and open a Weavon address.

The plugin needs Neovim 0.10 or later and the `weavon` program on the PATH. It has no Lua dependencies. Each command passes file names to `weavon` as separate arguments with `vim.system`, so a file name with spaces or quotes always works.

## Install

The plugin lives in the `plugins/weavon.nvim` folder of the Weavon repository. With lazy.nvim, add that folder to the runtime path in `config`.

```lua
{
  "weavon/weavon",
  config = function(plugin)
    vim.opt.rtp:append(plugin.dir .. "/plugins/weavon.nvim")
    require("weavon").setup({})
  end,
}
```

With packer.nvim, the `rtp` key does the same thing.

```lua
use({ "weavon/weavon", rtp = "plugins/weavon.nvim", config = function() require("weavon").setup() end })
```

## Commands

| Command | What it does |
| --- | --- |
| `:WeavonConvert [format] [output]` | Converts the buffer. With no format, it asks for one. |
| `:WeavonPdf [output]` | Writes a PDF with the built-in engine. |
| `:WeavonLint` | Checks the buffer, shows each finding as a diagnostic and opens the quickfix list. |
| `:WeavonFmt` | Rewrites the Markdown buffer in the canonical Weavon form. |
| `:WeavonDiff {other_file} [format] [output]` | Compares the older file with the buffer and writes an HTML redline. The format can also be `docx`, `pdf` or `criticmarkup`. |
| `:WeavonCheck` | Runs `weavon check --checks injection`, shows each finding as a diagnostic with its code, its rule and its place, and opens the quickfix list. |
| `:WeavonBuild [options]` | Runs `weavon build` in the current folder, which builds each target of `weavon.yaml`. The options go to `weavon build`, for example `--target pdf`. |
| `:WeavonOpen {address} [sha256]` | Opens the file of an address such as `notes.md#b12`, `report.pdf#p3` or `book.xlsx#Sales/A1:F40`. For a text file, the cursor moves to the start of the block. If the server gives no location, the cursor moves to the start of the file. |

The output goes next to the source file, for example `notes.md` gives `notes.html`. A buffer with unsaved changes works too, because the plugin sends the text of the buffer to `weavon`.

An address can have the SHA-256 of its file after it, as `weavon mcp` gives it in `revision.source_sha256`. Then `:WeavonOpen` opens the file only when the file has that SHA-256, and else shows `E_ADDRESS_STALE`. A relative path is in the current folder.

## Options

These are the defaults.

```lua
require("weavon").setup({
  cmd = "weavon",       -- the program to run
  lint_on_save = true,  -- check Markdown, reStructuredText, Org, LaTeX and HTML after each write
})
```

## Test

The tests run with LuaJIT and a small stand-in for the Neovim API.

```sh
luajit plugins/weavon.nvim/tests/test_weavon.lua
```
