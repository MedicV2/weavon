use mlua::Value;
use weavon_ast::{Attr, Block, Caption, Cell, Inline, MetaValue, Pandoc, Row, Table, Target};
use weavon_core::{Context, Error};

use super::{TEST_LIMITS, environment, filter_in_mode};
use crate::{FilterEnvironment, LuaFilter, LuaRuntime, Mode, RuntimeLimits, apply_filter};

/// Runs `test` on a thread with a 2 MB stack.
fn on_small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

/// A filter that reads and writes each element, so that the conversion in
/// both directions, the traversal and `tostring` reach each level.
const TOUCH_ALL: &[u8] = b"local count = 0\n\
    function Inline(el) count = count + #tostring(el) % 7; return el:clone() end\n\
    function Inlines(list) return list:clone() end\n\
    function Block(el) count = count + #pandoc.utils.stringify(el) % 7; return el end\n\
    function Blocks(list) return list:walk{} end\n\
    function Meta(meta) return meta end\n\
    function Pandoc(doc) assert(doc == doc:clone()); assert(pandoc.json.decode(pandoc.json.encode(doc)) == doc); return doc:walk{traverse = 'topdown', Str = function(s) return s end} end";

fn nest(levels: usize, leaf: Block, wrap: impl Fn(Block) -> Block) -> Block {
    let mut block = leaf;
    for _ in 0..levels {
        block = wrap(block);
    }
    block
}

fn leaf() -> Block {
    Block::Para(vec![Inline::Str("x".into())])
}

fn table_of(block: Block) -> Block {
    let cell = Cell {
        content: vec![block],
        ..Cell::default()
    };
    let row = Row {
        attr: Attr::default(),
        cells: vec![cell],
    };
    let mut table = Table::default();
    table.foot.rows.push(row);
    Block::Table(Box::new(table))
}

type Wrap = fn(Block) -> Block;

fn wrappers() -> Vec<(&'static str, Wrap)> {
    vec![
        ("BlockQuote", |b| Block::BlockQuote(vec![b])),
        ("Div", |b| Block::div(Attr::default(), vec![b])),
        ("BulletList", |b| Block::BulletList(vec![vec![b]])),
        ("OrderedList", |b| {
            Block::ordered_list(Default::default(), vec![vec![b]])
        }),
        ("DefinitionList", |b| {
            Block::DefinitionList(vec![(vec![Inline::Str("t".into())], vec![vec![b]])])
        }),
        ("Figure", |b| {
            Block::figure(Attr::default(), Caption::default(), vec![b])
        }),
        ("Table", table_of),
        ("Note", |b| Block::Para(vec![Inline::Note(vec![b])])),
        ("Emph", |b| match b {
            Block::Para(inlines) => Block::Para(vec![Inline::Emph(inlines)]),
            other => other,
        }),
        ("Link", |b| match b {
            Block::Para(inlines) => Block::Para(vec![Inline::link(
                Attr::default(),
                inlines,
                Target::new("u", ""),
            )]),
            other => other,
        }),
        ("Span", |b| match b {
            Block::Para(inlines) => Block::Para(vec![Inline::span(Attr::default(), inlines)]),
            other => other,
        }),
    ]
}

fn filter_error(doc: &mut Pandoc, source: &[u8]) -> Result<(), Error> {
    let filter = LuaFilter {
        path: "depth.lua",
        source,
    };
    apply_filter(doc, &filter, &environment(), &mut Context::pure())
}

#[test]
fn the_default_depth_limit_is_safe_for_each_container_kind() {
    on_small_stack(|| {
        for (name, wrap) in wrappers() {
            // 126 containers, the paragraph and its text: 128 levels. A
            // note is two levels: the note and the paragraph that holds it.
            let wraps = if name == "Note" { 63 } else { 126 };
            let mut doc = Pandoc {
                meta: Default::default(),
                blocks: vec![nest(wraps, leaf(), wrap)],
            };
            let before = doc.clone();
            filter_error(&mut doc, TOUCH_ALL).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(doc, before, "{name}");
        }
        let mut value = MetaValue::MetaInlines(vec![Inline::Str("x".into())]);
        for level in 0..126 {
            value = if level % 2 == 0 {
                MetaValue::MetaList(vec![value])
            } else {
                MetaValue::MetaMap([("k".into(), value)].into())
            };
        }
        let mut doc = Pandoc::default();
        doc.meta.insert("deep", value);
        let before = doc.clone();
        filter_error(&mut doc, TOUCH_ALL).unwrap();
        assert_eq!(doc, before);
    });
}

/// Takes a nested block apart one level at a time. The drop of the
/// document model recurses (D-003), so a deep tree must not be dropped.
fn dismantle(mut block: Block) {
    loop {
        let child = match &mut block {
            Block::BlockQuote(content) => content.pop(),
            Block::Div(b) => {
                let (_, content) = &mut **b;
                content.pop()
            }
            Block::Figure(b) => {
                let (_, _, content) = &mut **b;
                content.pop()
            }
            Block::BulletList(items) => items.pop().and_then(|mut item| item.pop()),
            Block::OrderedList(b) => {
                let (_, items) = &mut **b;
                items.pop().and_then(|mut item| item.pop())
            }
            Block::DefinitionList(items) => items
                .pop()
                .and_then(|(_, mut definitions)| definitions.pop())
                .and_then(|mut definition| definition.pop()),
            Block::Table(table) => table
                .foot
                .rows
                .pop()
                .and_then(|mut row| row.cells.pop())
                .and_then(|mut cell| cell.content.pop()),
            Block::Para(inlines) => match inlines.pop() {
                Some(Inline::Note(mut content)) => content.pop(),
                Some(Inline::Emph(content)) => Some(Block::Para(content)),
                Some(Inline::Link(b)) => Some(Block::Para(b.1)),
                Some(Inline::Span(b)) => Some(Block::Para(b.1)),
                _ => None,
            },
            _ => None,
        };
        match child {
            Some(child) => block = child,
            None => break,
        }
    }
}

#[test]
fn a_document_deeper_than_the_limit_gives_the_depth_error() {
    on_small_stack(|| {
        for levels in [1_000, 10_000, 100_000] {
            for (name, wrap) in wrappers() {
                let mut doc = Pandoc {
                    meta: Default::default(),
                    blocks: vec![nest(levels, leaf(), wrap)],
                };
                let error = filter_error(&mut doc, TOUCH_ALL).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "Error running filter 'depth.lua':\n\
                     the value is nested deeper than the limit of 128 levels",
                    "{name} at {levels}"
                );
                doc.blocks.drain(..).for_each(dismantle);
            }
        }
    });
}

#[test]
fn a_script_cannot_build_a_value_deeper_than_the_limit() {
    on_small_stack(|| {
        let scripts: [&[u8]; 6] = [
            b"local x = pandoc.Para 'a' for i = 1, 100000 do x = pandoc.BlockQuote{x} end",
            b"local x = pandoc.Str 'a' for i = 1, 100000 do x = pandoc.Emph{x} end",
            b"local x = pandoc.Para 'a' for i = 1, 10000 do x = pandoc.Div{pandoc.Para{pandoc.Note{x}}} end",
            b"local x = pandoc.Para 'a' for i = 1, 10000 do x = pandoc.BulletList{{x}} end",
            b"local x = pandoc.Para 'a' for i = 1, 10000 do \
              x = pandoc.Table({}, {}, pandoc.TableHead{pandoc.Row{pandoc.Cell{x}}}, {}, pandoc.TableFoot()) end",
            b"local x = 'a' for i = 1, 100000 do x = {x} end return {{Meta = function() return {deep = x} end}}",
        ];
        for source in scripts {
            let error = filter_error(&mut Pandoc::default(), source).unwrap_err();
            let message = error.to_string();
            assert!(
                message.contains("the value is nested deeper than the limit of 128 levels"),
                "{message}"
            );
        }
    });
}

#[test]
fn a_filter_function_cannot_grow_the_document_past_the_limit() {
    on_small_stack(|| {
        // Each call adds one level; the walk stops before the limit.
        let mut doc = Pandoc {
            meta: Default::default(),
            blocks: vec![nest(120, leaf(), |b| Block::BlockQuote(vec![b]))],
        };
        let source = b"function Para(el) \
            local x = el for i = 1, 20 do x = pandoc.Div{x} end return x end";
        let message = filter_error(&mut doc, source).unwrap_err().to_string();
        assert!(
            message.contains("nested deeper than the limit"),
            "{message}"
        );
    });
}

#[test]
fn shared_inline_nodes_stop_at_the_ast_node_limit() {
    let source = r#"
function Pandoc(doc)
    local child = pandoc.Str("word")
    for _ = 1, 6 do
        local parent = pandoc.Emph{}
        parent.content = {child, child, child, child, child, child, child, child, child, child}
        child = parent
    end
    doc.blocks = {pandoc.Para{child}}
    return doc
end
"#;
    for mode in [Mode::Full, Mode::Restricted, Mode::Sandboxed] {
        let start = std::time::Instant::now();
        let error = filter_in_mode(mode, source).unwrap_err().to_string();
        assert!(error.contains(crate::AST_NODE_LIMIT_MESSAGE), "{error}");
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(start.elapsed() < std::time::Duration::from_secs(1));
        }
    }
}

#[test]
fn repeated_text_stops_at_the_ast_string_byte_limit() {
    let mut context = Context::pure();
    context.limits.max_output_size = 8192;
    let filter = LuaFilter {
        path: "string-limit.lua",
        source: br#"
function Pandoc(doc)
    local text = pandoc.Str(string.rep("x", 3000))
    doc.blocks = {pandoc.Para{text, text, text}}
    return doc
end
"#,
    };
    let error = apply_filter(
        &mut Pandoc::default(),
        &filter,
        &FilterEnvironment::sandboxed("html"),
        &mut context,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains(crate::AST_BYTE_LIMIT_MESSAGE), "{error}");
}

#[test]
fn book_size_multi_hook_filter_passes_within_budget() {
    let mut blocks = Vec::with_capacity(20_000);
    for i in 0..20_000 {
        blocks.push(Block::Para(vec![
            Inline::Str("Paragraph".into()),
            Inline::Space,
            Inline::Str(i.to_string().into()),
            Inline::Space,
            Inline::Str("with".into()),
            Inline::Space,
            Inline::Str("short".into()),
            Inline::Space,
            Inline::Str("text.".into()),
        ]));
    }
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks,
    };
    let source = b"\
function Str(s) return s end
function Para(p) return p end
function Inlines(i) return i end
function Blocks(b) return b end
";
    let filter = LuaFilter {
        path: "book.lua",
        source,
    };
    let mut context = Context::pure();
    apply_filter(
        &mut doc,
        &filter,
        &FilterEnvironment::new("html"),
        &mut context,
    )
    .expect("20,000-paragraph multi-hook filter should pass");
    assert_eq!(doc.blocks.len(), 20_000);
}

#[test]
fn nested_calls_of_walk_stop_at_a_fixed_number() {
    on_small_stack(|| {
        let source = b"local function dive(el, n) \
              return el:walk{Str = function(s) return dive(pandoc.Emph{s}, n + 1) end} end \
            function Para(el) return dive(el, 1) end";
        let mut doc = Pandoc {
            meta: Default::default(),
            blocks: vec![leaf()],
        };
        let message = filter_error(&mut doc, source).unwrap_err().to_string();
        assert!(
            message.contains("more than 20 calls of walk are active"),
            "{message}"
        );
    });
}

/// One input class of the time measurement: a document of `n` repeated
/// constructs and a filter.
type TimeClass = (&'static str, fn(usize) -> Pandoc, &'static [u8]);

fn body(blocks: Vec<Block>) -> Pandoc {
    Pandoc {
        meta: Default::default(),
        blocks,
    }
}

fn words(n: usize) -> Vec<Inline> {
    (0..n)
        .map(|i| Inline::Str(format!("w{i}").into()))
        .collect()
}

fn time_classes() -> Vec<TimeClass> {
    vec![
        ("Str in one Para, typewise", |n| body(vec![Block::Para(words(n))]), b"function Str(s) return s end"),
        (
            "Str in one Para, topdown",
            |n| body(vec![Block::Para(words(n))]),
            b"return {{traverse = 'topdown', Str = function(s) return s end}}",
        ),
        ("Inlines of one Para", |n| body(vec![Block::Para(words(n))]), b"function Inlines(l) return l end"),
        (
            "Para blocks",
            |n| body((0..n).map(|_| leaf()).collect()),
            b"function Para(p) return {p} end",
        ),
        (
            "Blocks, topdown",
            |n| body((0..n).map(|_| leaf()).collect()),
            b"return {{traverse = 'topdown', Blocks = function(b) return b end, Para = function(p) return p end}}",
        ),
        (
            "BulletList items",
            |n| body(vec![Block::BulletList((0..n).map(|_| vec![leaf()]).collect())]),
            b"function Plain(p) return p end function Para(p) return p end",
        ),
        (
            "Table rows",
            |n| {
                let row = |_| Row {
                    attr: Attr::default(),
                    cells: vec![Cell {
                        attr: Attr::default(),
                        align: weavon_ast::Alignment::AlignDefault,
                        row_span: 1,
                        col_span: 1,
                        content: vec![leaf()],
                    }],
                };
                let table = Table {
                    bodies: vec![weavon_ast::TableBody {
                        body: (0..n).map(row).collect(),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                body(vec![Block::Table(Box::new(table))])
            },
            b"function Str(s) return s end",
        ),
        (
            "Note inlines",
            |n| {
                let notes = (0..n).map(|_| Inline::Note(vec![leaf()])).collect();
                body(vec![Block::Para(notes)])
            },
            b"function Note(x) return x end",
        ),
    ]
}

/// Rule 21c: each input class of 50,000 repeated constructs needs time
/// that grows linearly. The test prints the minimum of 3 runs at 12,500
/// and at 50,000 constructs.
#[test]
#[ignore = "a time measurement for the report; it needs about one minute"]
fn a_walk_over_many_constructs_needs_linear_time() {
    for (name, make, source) in time_classes() {
        let mut times = Vec::new();
        for n in [12_500, 50_000] {
            let best = (0..3)
                .map(|_| {
                    let mut doc = make(n);
                    let start = std::time::Instant::now();
                    filter_error(&mut doc, source).unwrap();
                    start.elapsed()
                })
                .min()
                .unwrap();
            times.push(best);
        }
        let ratio = times[1].as_secs_f64() / times[0].as_secs_f64();
        eprintln!(
            "{name}: {:?} at 12,500, {:?} at 50,000, ratio {ratio:.2}",
            times[0], times[1]
        );
        assert!(ratio < 10.0, "{name}: ratio {ratio}");
    }
}

/// Metadata nested to `levels` levels: lists or maps around one string.
fn deep_meta(levels: usize, wrap: fn(MetaValue) -> MetaValue) -> Pandoc {
    let mut value = MetaValue::MetaString("x".into());
    for _ in 1..levels {
        value = wrap(value);
    }
    let mut doc = Pandoc::default();
    doc.meta.0.insert("deep".into(), value);
    doc
}

#[test]
fn metadata_at_the_depth_limit_passes_and_one_level_more_fails() {
    on_small_stack(|| {
        let wraps: [fn(MetaValue) -> MetaValue; 2] = [
            |v| MetaValue::MetaList(vec![v]),
            |v| MetaValue::MetaMap([("k".into(), v)].into_iter().collect()),
        ];
        for wrap in wraps {
            assert!(filter_error(&mut deep_meta(128, wrap), b"return {}").is_ok());
            let error = filter_error(&mut deep_meta(129, wrap), b"return {}").unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("nested deeper than the limit of 128 levels"),
                "{error}"
            );
        }
    });
}

/// A state with the `pandoc` module and the depth limit of 128.
fn module_state(limits: RuntimeLimits) -> LuaRuntime {
    let runtime = LuaRuntime::with_limits(Mode::Full, limits).unwrap();
    crate::module::install(runtime.lua(), 128).unwrap();
    runtime
}

/// Runs `code` and returns the text of the value that it returns, or the
/// message of its error.
fn eval_or_error(runtime: &LuaRuntime, code: &str) -> String {
    match runtime
        .lua()
        .load(code)
        .set_name("@test.lua")
        .eval::<Value>()
    {
        Ok(value) => value.to_string().unwrap(),
        Err(error) => crate::runtime::message(&error),
    }
}

#[test]
fn make_sections_of_flat_headings_stops_at_the_depth_limit() {
    on_small_stack(|| {
        let runtime = module_state(RuntimeLimits {
            max_memory: Some(128 << 20),
            ..TEST_LIMITS
        });
        for count in [10_000, 100_000] {
            let code = format!(
                "local b = {{}} for i = 1, {count} do b[i] = pandoc.Header(i, 'x') end \
                 return tostring(pandoc.utils.make_sections(true, nil, b))"
            );
            let text = eval_or_error(&runtime, &code);
            assert!(
                text.contains("nested deeper than the limit of 128 levels"),
                "{text}"
            );
        }
        // Heading levels 1 to 126 nest 126 sections; the text of the last
        // heading is at level 128.
        let code = "local b = {} for i = 1, 126 do b[i] = pandoc.Header(i, 'x') end \
                    local s = pandoc.utils.make_sections(true, nil, b)[1] \
                    for _ = 1, 125 do s = s.content[2] end \
                    return s.content[1].attributes.number";
        assert_eq!(
            eval_or_error(&runtime, code),
            format!("1{}", ".1".repeat(125))
        );
        let code = "local b = {} for i = 1, 127 do b[i] = pandoc.Header(i, 'x') end \
                    return tostring(pandoc.utils.make_sections(true, nil, b))";
        assert!(eval_or_error(&runtime, code).contains("limit of 128 levels"));
    });
}

#[test]
fn make_sections_handles_heading_levels_beyond_one_thousand_within_memory_limit() {
    let runtime = module_state(TEST_LIMITS);
    let code = |level: i64| {
        format!(
            "local s = pandoc.utils.make_sections(true, nil, \
             {{pandoc.Header(1, 'a'), pandoc.Header({level}, 'b')}}) \
             return s[1].content[2].content[1].attributes.number"
        )
    };
    let expected = |level: usize| format!("1{}.1", ".0".repeat(level - 2));
    assert_eq!(eval_or_error(&runtime, &code(1000)), expected(1000));
    assert_eq!(eval_or_error(&runtime, &code(1001)), expected(1001));
    assert_eq!(eval_or_error(&runtime, &code(5000)), expected(5000));
    let multi = eval_or_error(
        &runtime,
        "local s = pandoc.utils.make_sections(true, nil, \
         {pandoc.Header(1, 'a'), pandoc.Header(1001, 'b'), \
          pandoc.Header(1001, 'c'), pandoc.Header(2, 'd')}) \
         return s[1].content[3].content[1].attributes.number:sub(-6) .. '|' .. \
                s[1].content[4].content[1].attributes.number",
    );
    assert_eq!(multi, ".0.0.2|1.1");
    // A huge gap still respects the Lua state's memory limit instead of
    // allocating without bound.
    let huge = eval_or_error(&runtime, &code(50_000_000));
    assert!(
        huge.contains("memory") || huge.contains("not enough memory"),
        "{huge}"
    );
    // Without numbers, no counter exists and each level passes.
    let text = eval_or_error(
        &runtime,
        "return #pandoc.utils.make_sections(false, nil, {pandoc.Header(1, 'a'), pandoc.Header(5000, 'b')})",
    );
    assert_eq!(text, "1");
}

const MODULE_TIME_CLASSES: [(&str, &str); 14] = [
    (
        "json encode list",
        "local t = {} for i = 1, N do t[i] = i end return #pandoc.json.encode(t)",
    ),
    (
        "json encode map",
        "local t = {} for i = 1, N do t['k' .. i] = 'v' end return #pandoc.json.encode(t)",
    ),
    (
        "json decode list",
        "return #pandoc.json.decode('[' .. string.rep('1,', N) .. '1]')",
    ),
    (
        "json decode string escapes",
        "return #pandoc.json.decode('\"' .. string.rep('\\\\n', N) .. '\"')",
    ),
    (
        "path normalize",
        "return #pandoc.path.normalize(string.rep('a/./', N))",
    ),
    (
        "text sub",
        "return #pandoc.text.sub(string.rep('\u{e9}', N), 2, -2)",
    ),
    (
        "date digits",
        "return pandoc.utils.normalize_date(string.rep('1', N))",
    ),
    (
        "date spaces",
        "return pandoc.utils.normalize_date('05' .. string.rep(' ', N) .. 'Jan 2023')",
    ),
    ("sha1", "return pandoc.utils.sha1(string.rep('ab', N))"),
    (
        "sections same level",
        "local b = {} for i = 1, N do b[i] = pandoc.Header(1, 'x') end return #pandoc.utils.make_sections(true, nil, b)",
    ),
    (
        "sections two levels",
        "local b = {} for i = 1, N do b[i] = pandoc.Header(1 + i % 2, 'x') end return #pandoc.utils.make_sections(true, nil, b)",
    ),
    (
        "sections divs",
        "local b = {} for i = 1, N do b[i] = pandoc.Div{pandoc.Header(2, 'x'), pandoc.Para'y'} end return #pandoc.utils.make_sections(true, nil, b)",
    ),
    (
        "section div classes",
        "local c = {} for i = 1, N do c[i] = 'c' .. i end return #pandoc.utils.make_sections(true, nil, {pandoc.Div({pandoc.Header(1, 'x', {'', c})}, {'', c})})",
    ),
    (
        "blocks to inlines",
        "local b = {} for i = 1, N do b[i] = pandoc.Para{pandoc.Str'x', pandoc.Space()} end return #pandoc.utils.blocks_to_inlines(b, {pandoc.Space()})",
    ),
];

/// Measures the module functions at 12,500 and 50,000 constructs.
#[test]
#[ignore = "a time measurement for the report"]
fn the_module_functions_need_linear_time() {
    let limits = RuntimeLimits {
        max_instructions: Some(20_000_000_000),
        max_memory: Some(512 << 20),
    };
    for (name, template) in MODULE_TIME_CLASSES {
        let mut times = Vec::new();
        for n in [12_500, 50_000] {
            let code = template.replace('N', &n.to_string());
            let best = (0..3)
                .map(|_| {
                    let runtime = module_state(limits);
                    let start = std::time::Instant::now();
                    let _ = eval_or_error(&runtime, &code);
                    start.elapsed()
                })
                .min()
                .unwrap();
            times.push(best);
        }
        let ratio = times[1].as_secs_f64() / times[0].as_secs_f64();
        eprintln!(
            "{name}: {:?} at 12,500, {:?} at 50,000, ratio {ratio:.2}",
            times[0], times[1]
        );
        assert!(ratio < 10.0, "{name}: ratio {ratio}");
    }
}

#[test]
fn a_value_that_contains_itself_gives_the_error_of_pandoc() {
    let cycles = [
        "function Div(d) d.content = {d} return d end",
        "function Div(d) d.content:insert(d) return d end",
        "function Str(s) local e = pandoc.Emph{} e.content = {e} return e end",
        "function Str(s) local n = pandoc.Note{} local p = pandoc.Para{} n.content = {p} p.content = {n} return n end",
        "function Div(d) local q = pandoc.BlockQuote{} local l = pandoc.BulletList{} q.content = {l} l.content = {{q}} return q end",
        "function Str(s) local c = pandoc.Citation('k', 'NormalCitation') local x = pandoc.Cite({}, {c}) c.prefix = {x} x.citations = {c} return x end",
        "function Pandoc(doc) local d = pandoc.Div{} d.content = {d} doc.blocks = {d} return doc end",
    ];
    for mode in [Mode::Full, Mode::Restricted] {
        for source in cycles {
            let source = source.to_string();
            on_small_stack(move || {
                let error = filter_in_mode(mode, &source).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "Error running filter 'cycle.lua':\nstack overflow (retrieving a list)",
                    "{source}"
                );
                assert_eq!(error.exit_code(), 83);
            });
        }
    }
}

#[test]
fn a_chain_of_changed_objects_stops_at_its_bound() {
    for mode in [Mode::Full, Mode::Restricted] {
        for (levels, passes) in [
            (24, true),
            (25, true),
            (64, true),
            (126, true),
            (129, false),
            (250, false),
            (10_000, false),
            (100_000, false),
        ] {
            on_small_stack(move || {
                for setter in ["x.content = {y}", "x.content:insert(y)"] {
                    let source = format!(
                        "function Pandoc(doc) local root = pandoc.Div{{}} local x = root \
                         for i = 1, {levels} do local y = pandoc.Div{{}} {setter} x = y end \
                         return pandoc.Pandoc{{root}} end"
                    );
                    let result = filter_in_mode(mode, &source);
                    if passes {
                        assert!(result.is_ok(), "{levels} {setter}: {result:?}");
                    } else {
                        let error = result.unwrap_err().to_string();
                        assert!(
                            error.contains("nested deeper than the limit of 128 levels"),
                            "{levels} {setter}: {error}"
                        );
                    }
                }
            });
        }
    }
}

/// Pandoc keeps any value that a caption setter gets and checks it at the
/// next conversion, so the setter gives no depth error.
#[test]
fn a_caption_over_the_limit_gives_the_depth_error_at_the_next_conversion() {
    on_small_stack(|| {
        let runtime = module_state(TEST_LIMITS);
        let outcome = |text: String| {
            if text.contains("nested deeper than the limit of 128 levels") {
                "too deep".to_owned()
            } else {
                text
            }
        };
        let table = "pandoc.Table({}, {}, pandoc.TableHead(), {}, pandoc.TableFoot())";
        let cases = [
            (
                "pandoc.Table({long = {x}}, {}, pandoc.TableHead(), {}, pandoc.TableFoot())",
                format!("local e = {table} e.caption = {{long = {{x}}}}"),
            ),
            (
                "pandoc.Figure({}, {long = {x}})",
                "local e = pandoc.Figure({}) e.caption = {long = {x}}".to_owned(),
            ),
        ];
        let mut outcomes = Vec::new();
        for divs in 120.. {
            let deep =
                format!("local x = pandoc.Para 'a' for i = 1, {divs} do x = pandoc.Div{{x}} end");
            if outcome(eval_or_error(&runtime, &format!("{deep} return 'built'"))) == "too deep" {
                break;
            }
            for (constructor, set) in &cases {
                let constructed = outcome(eval_or_error(
                    &runtime,
                    &format!("{deep} return {constructor}.tag"),
                ));
                assert_eq!(
                    eval_or_error(&runtime, &format!("{deep} {set} return 'kept'")),
                    "kept",
                    "{divs} {set}"
                );
                let converted = outcome(eval_or_error(
                    &runtime,
                    &format!("{deep} {set} return e:walk{{}}.tag"),
                ));
                assert_eq!(converted, constructed, "{divs} {set}");
                outcomes.push(constructed);
            }
        }
        assert!(outcomes.iter().any(|o| o == "too deep"), "{outcomes:?}");
        assert!(outcomes.iter().any(|o| o != "too deep"), "{outcomes:?}");
    });
}

/// A template value with `levels` lists (or maps with the key `k`)
/// around a text.
fn nested_variable(levels: usize, map: bool) -> weavon_templates::Val {
    use weavon_templates::{Context as Variables, Val};
    let mut value = Val::Simple(weavon_layout::text("x"));
    for _ in 0..levels {
        value = if map {
            Val::Map(Variables([("k".to_owned(), value)].into_iter().collect()))
        } else {
            Val::List(vec![value])
        };
    }
    value
}

/// Takes a nested value apart level by level: the drop of the type is
/// recursive, and a deep value would overflow the test stack.
fn take_apart(value: weavon_templates::Val) {
    use weavon_templates::Val;
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Val::List(items) => pending.extend(items),
            Val::Map(context) => pending.extend(context.0.into_values()),
            _ => {}
        }
    }
}

/// The result of an empty filter whose writer options hold the variable
/// `v` with `levels` levels.
fn filter_with_deep_variable(levels: usize, map: bool) -> Result<(), String> {
    let mut environment = environment();
    environment
        .writer_options
        .variables
        .0
        .insert("v".to_owned(), nested_variable(levels, map));
    let filter = LuaFilter {
        path: "empty.lua",
        source: b"",
    };
    let result = apply_filter(
        &mut Pandoc::default(),
        &filter,
        &environment,
        &mut Context::pure(),
    )
    .map_err(|error| error.to_string());
    let variables = std::mem::take(&mut environment.writer_options.variables);
    variables.0.into_values().for_each(take_apart);
    result
}

/// The variables of `PANDOC_WRITER_OPTIONS` at 10,000 and 100,000 levels give
/// the depth error on a 2 MB stack, for lists and for maps.
#[test]
fn deep_template_variables_give_the_depth_error() {
    on_small_stack(|| {
        for levels in [10_000, 100_000] {
            for map in [false, true] {
                let error = filter_with_deep_variable(levels, map).unwrap_err();
                assert!(
                    error.contains(&crate::peek::depth_message(128)),
                    "{levels} {map}: {error}"
                );
            }
        }
    });
}

/// The default limit of 128 levels is safe on a 2 MB stack for lists and for
/// maps.
#[test]
fn template_variables_at_the_depth_limit_pass() {
    on_small_stack(|| {
        for map in [false, true] {
            assert_eq!(filter_with_deep_variable(127, map), Ok(()), "{map}");
            assert!(filter_with_deep_variable(128, map).is_err(), "{map}");
        }
    });
}

fn nested_inlines_doc(chains: usize, depth: usize) -> Pandoc {
    let mut blocks = Vec::with_capacity(chains);
    for _ in 0..chains {
        let mut node = Inline::Str("leaf".into());
        for _ in 0..depth {
            node = Inline::Emph(vec![node]);
        }
        blocks.push(Block::Para(vec![node]));
    }
    Pandoc {
        meta: Default::default(),
        blocks,
    }
}

fn nested_blocks_doc(chains: usize, depth: usize) -> Pandoc {
    let mut blocks = Vec::with_capacity(chains);
    for _ in 0..chains {
        let mut node = Block::Para(vec![Inline::Str("leaf".into())]);
        for _ in 0..depth {
            node = Block::div(Attr::default(), vec![node]);
        }
        blocks.push(node);
    }
    Pandoc {
        meta: Default::default(),
        blocks,
    }
}

/// Verifies I-LUA-11: an unchanged deep walk shares copy-on-write
/// subtrees with zero extra Rust AST allocations, mutating one leaf rebuilds
/// only the modified path, and runtime stays linear in node count across
/// a 10x depth increase.
#[test]
fn deep_tree_walk_shares_subtrees_and_stays_linear() {
    // 1. Deterministic proof: walking a 100-deep tree with `return e` allocates
    //    zero new Rust AST nodes during the walk itself.
    let runtime = module_state(TEST_LIMITS);
    let lua = runtime.lua();
    let cx = crate::peek::Cx {
        lua,
        max_depth: 128,
    };
    let doc = nested_inlines_doc(40, 100);
    let mut sdoc = crate::tree::SPandoc::from_ast(lua, &doc).unwrap();
    let before_walk = lua
        .app_data_ref::<crate::tree::AstMemory>()
        .unwrap()
        .total_allocated_bytes();
    let filter_val: Value = lua
        .load("return { Inline = function(e) return e end, Inlines = function(l) return l end, Block = function(b) return b end, Blocks = function(l) return l end }")
        .eval()
        .unwrap();
    let filter = crate::walk::Filter::peek(&filter_val).unwrap();
    crate::walk::apply_fully(&cx, &filter, &mut sdoc).unwrap();
    let after_unchanged_walk = lua
        .app_data_ref::<crate::tree::AstMemory>()
        .unwrap()
        .total_allocated_bytes();
    assert_eq!(
        after_unchanged_walk, before_walk,
        "unchanged CoW walk must not allocate new Rust AST nodes"
    );
    assert_eq!(sdoc.to_ast(), doc);

    // Mutating 1 leaf in 1 of the 40 deep chains only allocates the 1 modified path,
    // not the other 39 chains.
    let mutate_val: Value = lua
        .load("local done = false; return { Str = function(s) if not done then done = true; s.text = 'changed'; return s end end }")
        .eval()
        .unwrap();
    let mutate = crate::walk::Filter::peek(&mutate_val).unwrap();
    crate::walk::apply_fully(&cx, &mutate, &mut sdoc).unwrap();
    let after_one_mutation = lua
        .app_data_ref::<crate::tree::AstMemory>()
        .unwrap()
        .total_allocated_bytes();
    let path_delta = after_one_mutation - after_unchanged_walk;
    assert!(
        path_delta < before_walk / 5,
        "mutating 1 of 40 chains allocated {path_delta} bytes vs {before_walk} total tree bytes"
    );

    // 2. Deterministic work-count and allocation linearity across 10x depth
    //    (same 10,000 nested elements: 1,000 chains x depth 10 vs 100 chains x depth 100).
    for (name, shallow, deep, filter_code, expected_shallow, expected_deep) in [
        (
            "Inline return e",
            nested_inlines_doc(1_000, 10),
            nested_inlines_doc(100, 100),
            "calls = 0; return { Inline = function(e) calls = calls + 1; return e end }",
            11_000i64,
            10_100i64,
        ),
        (
            "Block return b",
            nested_blocks_doc(1_000, 10),
            nested_blocks_doc(100, 100),
            "calls = 0; return { Block = function(b) calls = calls + 1; return b end }",
            11_000i64,
            10_100i64,
        ),
    ] {
        let measure = |template: &Pandoc| {
            let rt = module_state(TEST_LIMITS);
            let lua = rt.lua();
            let cx = crate::peek::Cx {
                lua,
                max_depth: 128,
            };
            let mut sdoc = crate::tree::SPandoc::from_ast(lua, template).unwrap();
            let filter_val: Value = lua.load(filter_code).eval().unwrap();
            let filter = crate::walk::Filter::peek(&filter_val).unwrap();
            let alloc_before = lua
                .app_data_ref::<crate::tree::AstMemory>()
                .unwrap()
                .total_allocated_bytes();
            let steps_before = lua
                .app_data_ref::<std::rc::Rc<crate::runtime::VmControl>>()
                .unwrap()
                .steps_charged();
            crate::walk::apply_fully(&cx, &filter, &mut sdoc).unwrap();
            let alloc_delta = lua
                .app_data_ref::<crate::tree::AstMemory>()
                .unwrap()
                .total_allocated_bytes()
                - alloc_before;
            let steps_delta = lua
                .app_data_ref::<std::rc::Rc<crate::runtime::VmControl>>()
                .unwrap()
                .steps_charged()
                - steps_before;
            let calls: i64 = lua.globals().get("calls").unwrap();
            assert_eq!(sdoc.to_ast(), *template, "{name}");
            (alloc_delta, steps_delta, calls)
        };
        let (alloc_shallow, steps_shallow, calls_shallow) = measure(&shallow);
        let (alloc_deep, steps_deep, calls_deep) = measure(&deep);
        assert_eq!(
            alloc_shallow, 0,
            "{name} shallow walk allocated {alloc_shallow}"
        );
        assert_eq!(alloc_deep, 0, "{name} deep walk allocated {alloc_deep}");
        assert_eq!(calls_shallow, expected_shallow, "{name} shallow callbacks");
        assert_eq!(calls_deep, expected_deep, "{name} deep callbacks");
        assert!(steps_shallow > 0, "{name} counted no VM steps");
        let ratio = steps_deep as f64 / steps_shallow as f64;
        assert!(
            ratio <= 1.25,
            "{name}: depth 100 ({steps_deep} steps) vs depth 10 ({steps_shallow} steps), ratio {ratio:.2}"
        );
    }

    // 3. Deterministic path-copy scaling: mutating one leaf at depth 100
    //    allocates linearly in depth (not O(d^2) or O(N)).
    let measure_leaf_mutation = |template: &Pandoc| {
        let rt = module_state(TEST_LIMITS);
        let lua = rt.lua();
        let cx = crate::peek::Cx {
            lua,
            max_depth: 128,
        };
        let mut sdoc = crate::tree::SPandoc::from_ast(lua, template).unwrap();
        let filter_val: Value = lua
            .load("local done = false; return { Str = function(s) if not done then done = true; s.text = 'changed'; return s end end }")
            .eval()
            .unwrap();
        let filter = crate::walk::Filter::peek(&filter_val).unwrap();
        let alloc_before = lua
            .app_data_ref::<crate::tree::AstMemory>()
            .unwrap()
            .total_allocated_bytes();
        crate::walk::apply_fully(&cx, &filter, &mut sdoc).unwrap();
        lua.app_data_ref::<crate::tree::AstMemory>()
            .unwrap()
            .total_allocated_bytes()
            - alloc_before
    };
    let mut_shallow = measure_leaf_mutation(&nested_inlines_doc(1_000, 10));
    let mut_deep = measure_leaf_mutation(&nested_inlines_doc(100, 100));
    assert!(mut_shallow > 0, "expected non-zero path copy at depth 10");
    assert!(
        mut_deep <= mut_shallow * 15,
        "depth-100 leaf mutation allocated {mut_deep} bytes vs depth-10 {mut_shallow} bytes (expected <= 15x)"
    );
}

/// Verifies I-LUA-11 for the `mut` filter of `tools/bench-walk.py` on the
/// `deep-30k-d120` shape. The filter changes each `Str` and each `Div`, so
/// the walk rebuilds each node. The work steps (Lua VM instructions and host
/// steps) grow linearly with the number of 120-deep chains.
#[test]
fn a_mut_walk_over_deep_divs_needs_linear_steps() {
    let steps_for = |chains: usize| {
        let template = nested_blocks_doc(chains, 120);
        let rt = module_state(TEST_LIMITS);
        let lua = rt.lua();
        let cx = crate::peek::Cx {
            lua,
            max_depth: 128,
        };
        let mut sdoc = crate::tree::SPandoc::from_ast(lua, &template).unwrap();
        let filter_val: Value = lua
            .load(
                "return { Str = function(s) s.text = s.text .. '!'; return s end, \
                 Div = function(d) d.classes:insert('k'); return d end }",
            )
            .eval()
            .unwrap();
        let filter = crate::walk::Filter::peek(&filter_val).unwrap();
        let control = || {
            lua.app_data_ref::<std::rc::Rc<crate::runtime::VmControl>>()
                .unwrap()
                .steps_charged()
        };
        let before = control();
        crate::walk::apply_fully(&cx, &filter, &mut sdoc).unwrap();
        let steps = control() - before;
        let Block::Div(div) = &sdoc.to_ast().blocks[0] else {
            panic!("expected a Div");
        };
        assert_eq!(div.0.classes, ["k"]);
        steps
    };
    let sizes = [61, 122, 245];
    let steps = sizes.map(steps_for);
    eprintln!("mut walk, depth 120: chains {sizes:?}, steps {steps:?}");
    for (pair, size) in steps.windows(2).zip(sizes.windows(2)) {
        let ratio = pair[1] as f64 / pair[0] as f64;
        let expected = size[1] as f64 / size[0] as f64;
        assert!(
            (ratio / expected - 1.0).abs() < 0.05,
            "steps {steps:?} for chains {sizes:?} are not linear"
        );
    }
}

/// Verifies I-LUA-07: Rust AST nodes created from Lua count against
/// `RuntimeLimits::max_memory` and release their accounted bytes on GC.
#[test]
fn rust_ast_memory_counts_against_max_memory_and_reclaims_on_gc() {
    let limits = RuntimeLimits {
        max_instructions: Some(50_000_000),
        max_memory: Some(8 << 20),
    };
    // Retaining 10,000 `pandoc.Str` nodes backed by the same 4 KB Lua string
    // uses ~40 MB in Rust AST storage while Lua's own heap stays small; it must
    // fail with `"not enough memory"` under an 8 MiB limit.
    let runtime = module_state(limits);
    let err = eval_or_error(
        &runtime,
        "local t = {}; local s = ('x'):rep(4000); \
         for i = 1, 10000 do t[i] = pandoc.Str(s) end; return #t",
    );
    assert!(err.contains("not enough memory"), "{err}");

    // Discarding temporary `pandoc.Str` nodes lets GC reclaim accounted Rust
    // bytes so allocating >40 MB cumulatively succeeds under an 8 MiB limit.
    let runtime = module_state(limits);
    let out = eval_or_error(
        &runtime,
        "local s = ('x'):rep(4000); local last; \
         for i = 1, 10000 do last = pandoc.Str(s) end; return #last.text",
    );
    assert_eq!(out, "4000");
}

#[test]
fn mediabag_insert_counts_against_max_memory() {
    let mut env = environment();
    env.mode = Mode::Sandboxed;
    env.limits = RuntimeLimits {
        max_instructions: Some(50_000_000),
        max_memory: Some(8 << 20),
    };
    let mut doc = Pandoc::default();
    let mut context = Context::pure();
    let filter = LuaFilter {
        path: "mem_mediabag.lua",
        source: b"local s = ('x'):rep(1024 * 1024)\n\
                  for i = 1, 20 do\n\
                    pandoc.mediabag.insert('f' .. i, 'text/plain', s .. i)\n\
                  end\n",
    };
    let err = apply_filter(&mut doc, &filter, &env, &mut context)
        .unwrap_err()
        .to_string();
    assert!(err.contains("not enough memory"), "{err}");
    assert!(
        context.media.len() < 10,
        "expected mediabag to stop under 8 MiB, got {} entries",
        context.media.len()
    );

    // Deleting inserted entries reclaims their tracked budget.
    let mut doc = Pandoc::default();
    let mut context = Context::pure();
    let reclaim = LuaFilter {
        path: "mediabag_reclaim.lua",
        source: b"local s = ('x'):rep(1024 * 1024)\n\
                  for i = 1, 20 do\n\
                    pandoc.mediabag.insert('f', 'text/plain', s)\n\
                    pandoc.mediabag.delete('f')\n\
                  end\n",
    };
    apply_filter(&mut doc, &reclaim, &env, &mut context).unwrap();
    assert!(context.media.is_empty());
}

/// Host memory and the Lua heap share one `max_memory`. A script that fills
/// the host side first cannot then give the Lua heap the full limit again.
#[test]
fn host_memory_and_the_lua_heap_share_max_memory() {
    let mut env = environment();
    env.mode = Mode::Sandboxed;
    env.limits = RuntimeLimits {
        max_instructions: Some(50_000_000),
        max_memory: Some(16 << 20),
    };
    let fill = |source: &'static [u8]| {
        let filter = LuaFilter {
            path: "mem_shared.lua",
            source,
        };
        apply_filter(&mut Pandoc::default(), &filter, &env, &mut Context::pure())
    };
    // 6 MiB on the host, then 11 MiB on the Lua heap: 17 MiB > 16 MiB.
    let err = fill(
        b"local s = ('x'):rep(1024 * 1024)\n\
          for i = 1, 6 do pandoc.mediabag.insert('f' .. i, 'text/plain', s .. i) end\n\
          collectgarbage() collectgarbage()\n\
          local keep = {}\n\
          for i = 1, 10 do keep[i] = s .. i end\n",
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("not enough memory"), "{err}");

    // When the host frees its memory, the Lua heap gets the memory back.
    fill(
        b"local s = ('x'):rep(1024 * 1024)\n\
          for i = 1, 6 do pandoc.mediabag.insert('f' .. i, 'text/plain', s .. i) end\n\
          for i = 1, 6 do pandoc.mediabag.delete('f' .. i) end\n\
          collectgarbage() collectgarbage()\n\
          local keep = {}\n\
          for i = 1, 10 do keep[i] = s .. i end\n",
    )
    .unwrap();
}

#[test]
fn json_decode_streams_within_max_memory() {
    let limits = RuntimeLimits {
        max_instructions: Some(50_000_000),
        max_memory: Some(8 << 20),
    };
    let runtime = module_state(limits);
    // 250,000 integers in JSON (~500 KB string) decodes to a >4 MB Lua array;
    // 2,000,000 integers (~4 MB string) must trip `"not enough memory"` cleanly
    // instead of returning nil or allocating an unbounded Rust Vec<Json>.
    let err = eval_or_error(
        &runtime,
        "local s = '[' .. ('1,'):rep(1000000) .. '1]'\n\
         local t = pandoc.json.decode(s)\n\
         return t == nil and 'nil' or tostring(#t)",
    );
    assert!(err.contains("not enough memory"), "{err}");
}

#[test]
fn layout_doubling_stops_within_max_memory() {
    let limits = RuntimeLimits {
        max_instructions: Some(50_000_000),
        max_memory: Some(8 << 20),
    };
    let runtime = module_state(limits);
    let err = eval_or_error(
        &runtime,
        "local L = pandoc.layout\n\
         local d = L.literal('x')\n\
         for i = 1, 40 do d = L.concat{d, d} end\n\
         return #L.render(d)",
    );
    assert!(
        err.contains("not enough memory") || err.contains("layout document exceeded size limit"),
        "{err}"
    );
    let used = runtime
        .lua()
        .app_data_ref::<crate::tree::AstMemory>()
        .unwrap()
        .used_rc()
        .get();
    assert!(
        used <= (8 << 20),
        "tracked layout bytes exceeded limit: {used}"
    );
}

#[test]
fn lpeg_capture_growth_stops_within_max_memory() {
    let limits = RuntimeLimits {
        max_instructions: Some(50_000_000),
        max_memory: Some(8 << 20),
    };
    let runtime = module_state(limits);
    let err = eval_or_error(
        &runtime,
        "local p = lpeg.Ct((lpeg.C(1))^0)\n\
         local s = ('x'):rep(1024 * 1024)\n\
         local t = p:match(s)\n\
         return #t",
    );
    assert!(err.contains("not enough memory"), "{err}");
    assert!(
        runtime.lua().used_memory() <= (8 << 20),
        "Lua allocator exceeded 8 MiB: {}",
        runtime.lua().used_memory()
    );
}

#[test]
fn userdata_str_loop_stops_within_max_memory() {
    let limits = RuntimeLimits {
        max_instructions: Some(50_000_000),
        max_memory: Some(8 << 20),
    };
    let runtime = module_state(limits);
    let err = eval_or_error(
        &runtime,
        "local t = {}; local i = 0\n\
         while true do\n\
           i = i + 1\n\
           t[i] = pandoc.Str(('x'):rep(100))\n\
         end",
    );
    assert!(err.contains("not enough memory"), "{err}");
    let host_used = runtime
        .lua()
        .app_data_ref::<crate::tree::AstMemory>()
        .unwrap()
        .used_rc()
        .get();
    let total = runtime.lua().used_memory().saturating_add(host_used);
    assert!(
        total <= (8 << 20),
        "combined Lua + host memory exceeded 8 MiB: {total}"
    );
}

#[test]
fn host_write_loop_stops_within_sandbox_budget() {
    struct DummyWriter;
    impl weavon_core::TextWriter for DummyWriter {
        fn write(
            &self,
            _doc: &Pandoc,
            _options: &weavon_core::WriterOptions,
            _context: &mut Context,
        ) -> weavon_core::Result<weavon_ast::Text> {
            Ok("<div></div>".into())
        }
    }
    fn dummy_writer(name: &str) -> Option<weavon_core::Writer> {
        (name == "html").then(|| weavon_core::Writer::Text(std::sync::Arc::new(DummyWriter)))
    }

    let mut env = environment();
    env.mode = Mode::Sandboxed;
    env.writers = dummy_writer;
    env.limits = RuntimeLimits {
        max_instructions: Some(5_000_000),
        max_memory: Some(64 << 20),
    };
    let mut doc = Pandoc::default();
    let mut context = Context::pure();
    context.limits.max_nesting_depth = 5_000;
    let filter = LuaFilter {
        path: "t_inside_write.lua",
        source: b"local b = {}\n\
                  for i = 1, 500 do\n\
                    b[i] = pandoc.Div({})\n\
                    if i > 1 then b[i].content = {b[i - 1]} end\n\
                  end\n\
                  local d = pandoc.Pandoc{b[500]}\n\
                  while true do pandoc.write(d, 'html') end\n",
    };
    let stack_for_raised_limit = 16 << 20;
    let err = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(stack_for_raised_limit)
            .spawn_scoped(scope, || {
                apply_filter(&mut doc, &filter, &env, &mut context)
            })
            .unwrap()
            .join()
            .unwrap()
    })
    .unwrap_err()
    .to_string();
    assert!(
        err.contains(crate::INSTRUCTION_LIMIT_MESSAGE),
        "expected instruction limit stop, got: {err}"
    );
}
