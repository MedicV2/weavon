# Print booklets, handouts, and labels

Use [booklets_and_labels.py](../../tools/recipes/booklets_and_labels.py) to arrange short text items on A4 sheets.
The script uses the default Weavon PDF writer and checks the page count with `weavon pdf info`.
It needs no `pdf-edit` build. It lays out text before conversion.

## Prepare the items

Save the following text as `cards.txt` in UTF-8. Put a blank line between items.
A line break inside an item starts a new line in the same panel.

```text
Library open day
Saturday, 10 am

Welcome desk
Collect a map here.

Reading room
Meet the local authors.

Exit desk
Return your badge here.
```

## Print a folded booklet

```sh
python3 tools/recipes/booklets_and_labels.py booklet cards.txt -o booklet.pdf
weavon pdf info booklet.pdf
```

The first side has pages 4 and 1. The back has pages 2 and 3.
For longer booklets, the script adds blank pages at the end to make a multiple of four.
It orders the sheets with the outer sheet first.

Print both sides at actual size on landscape A4. Flip on the short edge.
Nest the sheets and fold them down the middle.

## Cut handouts or labels

```sh
python3 tools/recipes/booklets_and_labels.py handouts cards.txt -o handouts.pdf
python3 tools/recipes/booklets_and_labels.py labels cards.txt -o labels.pdf
```

Print one side at actual size on portrait A4. Cut along the table lines.
Handouts use two columns and two rows. Labels use two columns and six rows.
Use plain paper or uncut label stock. The script fills each row from left to right.

A booklet panel holds up to 32 lines, a handout 24, and a label 8.
The script wraps long lines. If an item overflows, shorten it and run the command again.
A successful run replaces the selected output PDF.

## Test

The [print tests](../../tools/recipes/tests/test_booklets_and_labels.py) check the fold order and blank pages.
They read each PDF back to check the page count, orientation, and text order.
