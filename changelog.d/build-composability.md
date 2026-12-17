### Added

- `--map TRACK` before an `-o` keeps one track of the input in that output, and `--map=-TRACK` removes the track. The tracks are `body`, `notes`, `comments`, `images`, and `lang:TAG`. For example, `weavon deck.pptx --map body -o public.html --map notes -o speaker.md` writes the slides and the speaker notes from one read of the deck.
- `weavon build` reads a chapter that is an `.svg`, `.png`, `.jpg`, `.jpeg`, or `.gif` file as one image. So `weavon build --target pdf,docx,html,epub report.md sales.csv chart.svg` makes a PDF, a Word document, a website, and an EPUB of one report in one run.
