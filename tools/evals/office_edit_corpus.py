#!/usr/bin/env python3
"""The 1,000-case Office edit gate (claims M11c, M11f and M39).

750 text cases replace text across run boundaries in DOCX, PPTX and XLSX or
set a cell. 200 structural cases insert a paragraph, a table row, a slide or
a sheet row. 50 chart cases add an editable chart to a slide or a sheet.

A case passes when the output passes tools/check_ooxml_package.py, each
untouched part keeps its bytes, the edit gives the expected text or cells,
and each untouched paragraph, shape, slide and cell keeps its locator.

usage: office_edit_corpus.py generate CORPUS
       office_edit_corpus.py reference CORPUS OUTPUTS
       office_edit_corpus.py verify CORPUS OUTPUTS [--report FILE]
       office_edit_corpus.py selftest
       office_edit_corpus.py lock [--write]
"""

from __future__ import annotations

import sys
from pathlib import Path

import office_charts as charts
import office_structure as structure
import office_text as text
from corpus import Gate, Op, main

HERE = Path(__file__).resolve().parent

GATE = Gate(
    "office",
    (
        Op("docx.replace_text", "docx", 250, text.build_docx_replace, text.apply_docx_replace, text.check_docx_paragraphs),
        Op("pptx.replace_text", "pptx", 250, text.build_pptx_replace, text.apply_pptx_replace, text.check_pptx_shapes),
        Op("xlsx.replace_text", "xlsx", 125, text.build_xlsx_replace, text.apply_xlsx_replace, text.check_xlsx_cells),
        Op("xlsx.set_cell", "xlsx", 125, text.build_xlsx_set_cell, text.apply_xlsx_set_cell, text.check_xlsx_cells),
        Op("docx.insert_paragraph", "docx", 50, structure.build_docx_insert_paragraph, structure.apply_docx_insert_paragraph, text.check_docx_paragraphs),
        Op("docx.insert_table_row", "docx", 50, structure.build_docx_insert_row, structure.apply_docx_insert_row, text.check_docx_paragraphs),
        Op("pptx.insert_slide", "pptx", 50, structure.build_pptx_insert_slide, structure.apply_pptx_insert_slide, structure.check_pptx_slides),
        Op("xlsx.insert_row", "xlsx", 50, structure.build_xlsx_insert_row, structure.apply_xlsx_insert_row, text.check_xlsx_cells),
        *charts.chart_ops(),
    ),
    HERE / "office_corpus.lock",
)

if __name__ == "__main__":
    sys.exit(main(GATE))
