# Recipes

A recipe is a tested way to do one job with the `weavon` commands of today. Each recipe is a page in this folder and a script, a Lua filter, or a defaults file in [`tools/recipes/`](../../tools/recipes/). A recipe adds no code to the `weavon` program.

| Recipe | Job |
| --- | --- |
| [Hot folder](hot-folder.md) | Convert each file that lands in a folder, once, also after a crash |
| [Device profiles](device-profiles.md) | Output settings for reMarkable, Kindle, a phone, Word, Google Docs, Slack, and arXiv |
| [Code tangle](code-tangle.md) | Write the code blocks of a document to source files, and find drift in CI |
| [RSS digest](rss-digest.md) | Join saved RSS and Atom files into one EPUB or PDF |
| [Finance workbook](finance-workbook.md) | Write an account list to XLSX with typed columns, and reconcile a statement with a ledger |
| [Writing tools](writing-tools.md) | Anki cards, a chapter report, a table of authorities, and preview cards |
| [Clip and dates](clip-and-dates.md) | Clipboard text to Markdown, and the dates of a document to a calendar |
| [Booklets, handouts, and labels](booklets-and-labels.md) | Arrange text on A4 sheets for folding or cutting |
| [FOIA disclosure kit](foia-kit.md) | Redact transcripts and verify a PDF for each recipient |

The scripts need Python 3.11 or later and use only its standard library, so they run on macOS, Linux, and Windows. Run the commands of a page from the root of the repository, or change `tools/recipes/` to the folder where you keep the files.

## Test the recipes

Each page has a test with the same name, with each hyphen as an underscore. For example, the test of `docs/recipes/hot-folder.md` is `tools/recipes/tests/test_hot_folder.py`. Run each recipe test with a `weavon` program:

```sh
python3 tools/recipes/run_recipes.py --weavon target/debug/weavon
```

The script prints one line for each recipe with `pass` or `fail` and the count of tests, and exits with code 1 when a recipe fails. A test that skips counts as a failure. The workflow `.github/workflows/recipes.yml` runs the same script through `python3 -B scripts/gate.py --profile recipes` on each release tag and on each pull request that changes a recipe.

Without a `weavon` program, `python3 -m unittest discover -s tools/recipes/tests` runs only the tests that need no program and skips the others.
