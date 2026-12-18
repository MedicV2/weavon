# Prepare a Freedom of Information Act disclosure

Use [foia_kit.py](../../tools/recipes/foia_kit.py) to make one redacted PDF per recipient.
Start with a reviewed UTF-8 text transcript. The script treats markup as text.
Each PDF shows the recipient code and a canary, a reference code for that copy.

## Prepare the private files

Keep both input files private. Save the transcript as `minutes.txt`.

```text
The board approved the library extension.
Contact ada@example.org about Orchid Lane.
```

Save each additional term to remove on a separate line in `private.txt`.

```text
Orchid Lane
```

## Make the copies

Use a new output folder. Choose public recipient codes that contain no private terms.

```sh
python3 tools/recipes/foia_kit.py create minutes.txt --terms private.txt \
  --recipient Press --recipient Library -o disclosure
```

The script runs `weavon redact --profile all --ignore-case --verify` with your terms file.
It checks the PDF verification report and reads the text back.
If any copy fails, the script publishes no output folder.

Check `disclosure/Press.pdf` and `disclosure/Library.pdf` before release.
Check each visible recipient code and canary. Review the text for information that the detectors and the term list missed.
Send each recipient only their own copy.

## Verify a copy

The PDF contains the SHA-256 digest of the original transcript bytes.
A second digest covers the first digest and all PDF bytes outside the checksum record.
The recipient can check the file without the transcript or Weavon.

```sh
python3 tools/recipes/foia_kit.py verify disclosure/Press.pdf
```

To compare the embedded digest with your private original, add `--source`.

```sh
python3 tools/recipes/foia_kit.py verify disclosure/Press.pdf --source minutes.txt
```

A mismatch exits with code 2. Even a line ending change alters the source digest.
The checksums detect changes. Anyone who can rewrite the file can also replace both digests.
Use a trusted signature if you need proof of origin.

## Test

The [disclosure tests](../../tools/recipes/tests/test_foia_kit.py) check each visible code and search for private text.
They also test a failed redaction and one-byte changes to the source, the PDF, and its checksum record.
