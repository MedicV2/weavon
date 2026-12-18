//! The streaming XML parser that builds the DOM.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use weavon_ast::Text;
use weavon_core::shared::named_entity;
use weavon_core::shared::xml_scan::{self, AttributeNames, Attributes, Kind, Scanner};

use super::chars::{first_invalid_xml_char, is_xml_whitespace};
use super::{
    ATTR_BYTES, DomCharge, ExternalEntities, INITIAL_ATTR_RESERVE_MAX, LINEAR_ATTR_CHECK_MAX,
    MAX_ENTITY_DEPTH, NODE_BYTES, NS_DECL_BYTES, PiCallback, QName, SHARED_STR_BYTES, XML_NS_URI,
    XmlBudget, XmlElement, XmlError, XmlLimits, XmlNode, XmlOptions, XmlParseError, XmlPos,
    check_xmlns_binding, count_unquoted_eq, syntax_at,
};

mod doctype;

pub(super) fn parse_nodes(
    input: &str,
    budget: &XmlBudget,
    options: XmlOptions,
    fragment: bool,
    on_pi: Option<PiCallback<'_>>,
    default_namespaces: &[(&str, &str)],
) -> Result<Vec<XmlNode>, XmlParseError> {
    if let Some((idx, ch)) = first_invalid_xml_char(input) {
        return Err(syntax_at(input, idx..idx + ch.len_utf8(), "invalid XML 1.0 character").into());
    }
    let mut parser = Parser::new(input, budget, options, fragment, on_pi, default_namespaces);
    if let Err(error) = parser.parse_stream(input, 0, None) {
        return Err(parser.external_reference(error));
    }
    budget.commit(parser.dom.used());
    Ok(parser.nodes)
}

struct OpenElement {
    element: XmlElement,
    bound_prefixes: Vec<Option<Arc<str>>>,
    /// The index of the first child of this element in `Parser::pending`.
    children_start: usize,
    /// 0-based pre-order element index assigned when this element opened.
    element_id: usize,
}

type NsBindings = Vec<(Option<Arc<str>>, Vec<Arc<str>>)>;

struct Parser<'a, 'pi> {
    root_input: &'a str,
    limits: XmlLimits,
    external_entities: ExternalEntities,
    options: XmlOptions,
    stack: Vec<OpenElement>,
    /// The children of all open elements, the innermost last. A closed
    /// element moves its children to a vector of the exact size, which
    /// saves the growth copies and the spare capacity of each element.
    pending: Vec<XmlNode>,
    nodes: Vec<XmlNode>,
    fragment: bool,
    element_count: usize,
    on_pi: Option<PiCallback<'pi>>,
    namespaces: NsBindings,
    interned: Vec<Arc<str>>,
    entities: BTreeMap<Text, Text>,
    external_system_ids: BTreeMap<Text, Text>,
    /// The parameter entities under [`ExternalEntities::Refuse`]: the system
    /// identifier of an external one, `None` for an internal one.
    parameter_entities: BTreeMap<Text, Option<Text>>,
    entity_bytes: usize,
    dom: DomCharge,
    expanding: Vec<Text>,
    seen_doctype: bool,
    /// Changes each time a namespace binding starts or ends.
    ns_generation: u64,
    /// The last prefix that [`Parser::resolve_prefix`] resolved, its
    /// namespace, and the `ns_generation` of that resolution.
    prefix_cache: Option<(Arc<str>, Option<Arc<str>>, u64)>,
}

impl<'a, 'pi> Parser<'a, 'pi> {
    fn new(
        root_input: &'a str,
        budget: &XmlBudget,
        options: XmlOptions,
        fragment: bool,
        on_pi: Option<PiCallback<'pi>>,
        default_namespaces: &[(&str, &str)],
    ) -> Self {
        let mut parser = Self {
            root_input,
            limits: budget.limits,
            external_entities: budget.external_entities,
            options,
            stack: Vec::new(),
            pending: Vec::new(),
            nodes: Vec::new(),
            fragment,
            element_count: 0,
            on_pi,
            namespaces: Vec::new(),
            interned: Vec::new(),
            entities: BTreeMap::new(),
            external_system_ids: BTreeMap::new(),
            parameter_entities: BTreeMap::new(),
            entity_bytes: 0,
            dom: DomCharge::new(budget),
            expanding: Vec::new(),
            seen_doctype: false,
            ns_generation: 0,
            prefix_cache: None,
        };
        let xml_prefix: Arc<str> = Arc::from("xml");
        let xml_uri: Arc<str> = Arc::from(XML_NS_URI);
        parser.interned.push(Arc::clone(&xml_uri));
        parser.interned.push(Arc::clone(&xml_prefix));
        parser.namespaces.push((Some(xml_prefix), vec![xml_uri]));
        for &(prefix, uri) in default_namespaces {
            if prefix.is_empty()
                || uri.is_empty()
                || matches!(prefix, "xml" | "xmlns")
                || parser
                    .namespaces
                    .iter()
                    .any(|(k, _)| k.as_deref() == Some(prefix))
            {
                continue;
            }
            let p: Arc<str> = Arc::from(prefix);
            let u: Arc<str> = Arc::from(uri);
            parser.interned.push(Arc::clone(&u));
            parser.interned.push(Arc::clone(&p));
            parser.namespaces.push((Some(p), vec![u]));
        }
        parser
    }

    fn push_ns(&mut self, prefix: Option<Arc<str>>, uri: Arc<str>) {
        if let Some((_, uris)) = self.namespaces.iter_mut().find(|(k, _)| *k == prefix) {
            uris.push(uri);
        } else {
            self.namespaces.push((prefix, vec![uri]));
        }
    }

    fn intern(&mut self, s: &str) -> Result<Arc<str>, XmlError> {
        match self.interned.binary_search_by(|a| a.as_ref().cmp(s)) {
            Ok(i) => Ok(Arc::clone(&self.interned[i])),
            Err(i) => {
                self.dom.charge(SHARED_STR_BYTES.saturating_add(s.len()))?;
                let arc: Arc<str> = Arc::from(s);
                self.interned.insert_at(i, Arc::clone(&arc));
                Ok(arc)
            }
        }
    }

    fn syntax_span(&self, span: Range<usize>, detail: impl AsRef<str>) -> XmlError {
        self.syntax_span_str(span, detail.as_ref())
    }

    #[cold]
    #[inline(never)]
    fn syntax_span_str(&self, span: Range<usize>, detail: &str) -> XmlError {
        syntax_at(self.root_input, span, detail)
    }

    fn unknown_entity(&self, span: &Range<usize>, name: &str) -> XmlError {
        XmlError::UnknownEntity {
            start: XmlPos::at(self.root_input, span.start),
            end: XmlPos::at(self.root_input, span.end),
            name: text_from(name),
        }
    }

    /// Returns `error` as a reference to an external entity when it is an
    /// unknown entity whose name the DTD declares as external. A name after
    /// `%` is a parameter entity.
    fn external_reference(&self, error: XmlError) -> XmlParseError {
        let XmlError::UnknownEntity { start, end, name } = error else {
            return error.into();
        };
        let system_id = match name.strip_prefix('%') {
            Some(parameter) => self.parameter_entities.get(parameter).cloned().flatten(),
            None => self.external_system_ids.get(&*name).cloned(),
        };
        match system_id {
            Some(system_id) => XmlParseError::ExternalEntity {
                start,
                end,
                name,
                system_id,
            },
            None => XmlError::UnknownEntity { start, end, name }.into(),
        }
    }

    fn lookup_entity(&mut self, name: &str) -> Result<Option<&'static str>, XmlError> {
        // The longest HTML entity name has 31 characters before its semicolon.
        if self.options.html_entities
            && name.len() <= 31
            && let Some(value) = named_entity(&weavon_ast::join_text!(name, ";"))
        {
            return Ok(Some(value));
        }
        let value = self.options.extra_entities.and_then(|lookup| lookup(name));
        if let Some(value) = value {
            self.charge_entity_bytes(value.len())?;
        }
        Ok(value)
    }

    fn parse_stream(
        &mut self,
        src: &str,
        entity_depth: usize,
        origin: Option<Range<usize>>,
    ) -> Result<(), XmlError> {
        if entity_depth > MAX_ENTITY_DEPTH {
            return Err(XmlError::EntityBudget);
        }
        let input = if origin.is_none() {
            src.strip_prefix('\u{FEFF}').unwrap_or(src)
        } else {
            src
        };
        let bom_len = src.len() - input.len();
        let mut reader = Scanner::new(input.as_bytes());
        let base_depth = self.stack.len();
        loop {
            let start = reader.position() + bom_len;
            let event = reader.read();
            let end = reader.position() + bom_len;
            let span = origin.clone().unwrap_or(start..end);
            let event = event.map_err(|error| {
                let at = if matches!(error, xml_scan::Error::DoctypeName) {
                    end - 1
                } else {
                    start
                };
                self.syntax_span(origin.clone().unwrap_or(at..end), error.message())
            })?;
            let body = input.at(event.body);
            match event.kind {
                Kind::Start | Kind::Empty => {
                    self.on_start(body, &span, event.kind == Kind::Empty)?
                }
                Kind::End => self.on_end(xml_scan::end_name(body), span, base_depth)?,
                Kind::Text => {
                    if body.starts_with('&') {
                        return Err(self.syntax_span(
                            span,
                            "entity or character reference not closed: `;` not found before end of input",
                        ));
                    }
                    self.push_text(&xml_scan::normalize_text(body), &span)?;
                }
                Kind::CData => self.push_text(body, &span)?,
                Kind::Reference => self.on_general_ref(body, span, entity_depth)?,
                Kind::Doctype => {
                    if entity_depth > 0 {
                        return Err(self.syntax_span(span, "DOCTYPE not allowed inside entity"));
                    }
                    if self.seen_doctype
                        || !self.stack.is_empty()
                        || self.nodes.iter().any(
                            |node| !matches!(node, XmlNode::Text(text) if is_xml_whitespace(text)),
                        )
                    {
                        return Err(self.syntax_span(span, "unexpected DOCTYPE"));
                    }
                    self.seen_doctype = true;
                    self.parse_doctype(body, span)?;
                }
                Kind::Comment => {
                    if let Some(at) = body
                        .find("--")
                        .or_else(|| body.ends_with('-').then(|| body.len() - 1))
                    {
                        let at = start + "<!--".len() + at;
                        return Err(self.syntax_span(
                            origin.clone().unwrap_or(at..end),
                            "forbidden string `--` was found in a comment",
                        ));
                    }
                }
                Kind::Declaration => {}
                Kind::Pi => {
                    if let Some(on_pi) = self.on_pi.as_deref_mut() {
                        let (target, content) = xml_scan::split_name(body);
                        let content = content.trim_start_matches([' ', '\t', '\r', '\n']);
                        let parent = self.stack.last().map(|open| open.element_id);
                        on_pi(parent, target, content);
                    }
                }
                Kind::Eof => {
                    if self.stack.len() > base_depth
                        && let Some(open) = self.stack.last()
                    {
                        return Err(self.syntax_span(
                            span,
                            weavon_ast::join_text!(
                                "unclosed element <",
                                open.element.name.local,
                                ">"
                            ),
                        ));
                    }
                    return Ok(());
                }
            }
        }
    }

    fn on_start(&mut self, tag: &str, span: &Range<usize>, empty: bool) -> Result<(), XmlError> {
        if !self.fragment && !self.nodes.is_empty() {
            return Err(self.syntax_span(span.clone(), "multiple root elements"));
        }
        if self.stack.len() >= self.limits.max_depth {
            return Err(XmlError::Depth(self.limits.max_depth));
        }

        let (raw_name, raw_attrs) = xml_scan::split_name(tag);
        if raw_name.is_empty() {
            return Err(self.syntax_span(span.clone(), "empty element name"));
        }
        if !self.fragment && !xml_scan::is_name(raw_name) {
            return Err(self.syntax_span(span.clone(), "invalid element name"));
        }

        let mut ns_decls: Vec<(Option<Arc<str>>, Arc<str>)> = Vec::new();
        let mut bound_prefixes: Vec<Option<Arc<str>>> = Vec::new();
        // The attributes keep the raw name in `local` until the namespace
        // declarations of the whole tag are known.
        let mut attrs: Vec<(QName, Text)> = Vec::new();

        let attr_bound = count_unquoted_eq(raw_attrs.as_bytes());
        let mut attributes = Attributes::new(tag, raw_name.len());
        let mut names = AttributeNames::new(tag);
        while let Some(attr) = attributes.read().map_err(|error| {
            self.syntax_span(
                span.clone(),
                weavon_ast::join_text!("position ", error.at, ": malformed attribute"),
            )
        })? {
            if let Some(previous) = names.insert(&attr) {
                return Err(self.syntax_span(
                    span.clone(),
                    format!(
                        "position {}: duplicated attribute, previous declaration at position {previous}",
                        attr.at,
                    ),
                ));
            }
            let key = attr.name;
            if !self.fragment && !xml_scan::is_name(key) {
                return Err(self.syntax_span(span.clone(), "invalid attribute name"));
            }
            if !self.fragment && attr.value.contains('<') {
                return Err(self.syntax_span(span.clone(), "unescaped '<' in attribute"));
            }
            let value = self.expand_attr_value(attr.value, span)?;
            if value.len() > self.limits.max_attr_bytes {
                return Err(XmlError::EntityBudget);
            }
            if key == "xmlns" {
                if let Err(msg) = check_xmlns_binding(None, &value) {
                    return Err(self.syntax_span(span.clone(), msg));
                }
                let uri = self.intern(&value)?;
                self.dom.charge_nodes(1, NS_DECL_BYTES)?;
                self.push_ns(None, Arc::clone(&uri));
                bound_prefixes.push(None);
                self.ns_generation += 1;
                ns_decls.push((None, uri));
            } else if let Some(prefix) = key.strip_prefix("xmlns:") {
                if let Err(msg) = check_xmlns_binding(Some(prefix), &value) {
                    return Err(self.syntax_span(span.clone(), msg));
                }
                let p = self.intern(prefix)?;
                let uri = self.intern(&value)?;
                self.dom.charge_nodes(1, NS_DECL_BYTES)?;
                self.push_ns(Some(Arc::clone(&p)), Arc::clone(&uri));
                bound_prefixes.push(Some(Arc::clone(&p)));
                self.ns_generation += 1;
                ns_decls.push((Some(p), uri));
            } else {
                self.dom
                    .charge_nodes(1, ATTR_BYTES + key.len().saturating_add(value.len()))?;
                if attrs.capacity() == 0 {
                    attrs.reserve_exact(attr_bound.min(INITIAL_ATTR_RESERVE_MAX));
                }
                let raw = QName {
                    ns: None,
                    prefix: None,
                    local: text_from(key),
                };
                attrs.push((raw, value));
            }
        }

        let elem_name = self.resolve_qname(raw_name, span)?;
        self.dom
            .charge_nodes(1, NODE_BYTES + elem_name.local.len())?;
        for (name, _) in &mut attrs {
            self.resolve_attr_qname(name, span)?;
        }
        self.check_duplicate_resolved_attrs(&attrs, span)?;

        let element = XmlElement {
            name: elem_name,
            attrs,
            ns_decls,
            children: Vec::new(),
        };
        let element_id = self.element_count;
        self.element_count += 1;
        self.stack.push(OpenElement {
            element,
            bound_prefixes,
            children_start: self.pending.len(),
            element_id,
        });
        if empty {
            self.pop_element();
        }
        Ok(())
    }

    fn on_end(
        &mut self,
        raw_end: &str,
        span: Range<usize>,
        base_depth: usize,
    ) -> Result<(), XmlError> {
        let (prefix, local) = raw_end
            .split_once(':')
            .map_or((None, raw_end), |(p, l)| (Some(p), l));
        if self.stack.len() > base_depth
            && let Some(open) = self.stack.last()
            && open.element.name.local == local
            && open.element.name.prefix.as_deref() == prefix
        {
            self.pop_element();
            return Ok(());
        }
        Err(self.syntax_span(
            span,
            weavon_ast::join_text!("Unexpected close tag ", raw_end),
        ))
    }

    fn pop_element(&mut self) {
        if let Some(open) = self.stack.pop() {
            for prefix in &open.bound_prefixes {
                if let Some((_, uris)) = self.namespaces.iter_mut().find(|(k, _)| k == prefix) {
                    uris.pop();
                }
            }
            if !open.bound_prefixes.is_empty() {
                self.ns_generation += 1;
            }
            let mut element = open.element;
            element.children = self.pending.drain(open.children_start..).collect();
            self.children().push(XmlNode::Element(element));
        }
    }

    fn push_text(&mut self, text: &str, span: &Range<usize>) -> Result<(), XmlError> {
        if text.is_empty() {
            return Ok(());
        }
        if first_invalid_xml_char(text).is_some() {
            return Err(self.syntax_span(span.clone(), "invalid XML 1.0 character in text"));
        }
        if !self.fragment && self.stack.is_empty() {
            if is_xml_whitespace(text) {
                return Ok(());
            }
            return Err(self.syntax_span(span.clone(), "character data outside root element"));
        }
        let adding_node = !matches!(self.last_child(), Some(XmlNode::Text(_)));
        self.dom.charge_nodes(
            usize::from(adding_node),
            usize::from(adding_node) * NODE_BYTES + text.len(),
        )?;
        if let Some(XmlNode::Text(prev)) = self.last_child() {
            prev.push_str(text);
        } else {
            self.children().push(XmlNode::Text(text_from(text)));
        }
        Ok(())
    }

    /// The vector that takes the next child: `pending` in an element,
    /// else the top-level nodes.
    fn children(&mut self) -> &mut Vec<XmlNode> {
        if self.stack.is_empty() {
            &mut self.nodes
        } else {
            &mut self.pending
        }
    }

    /// The last child of the innermost open element, or the last top-level node.
    fn last_child(&mut self) -> Option<&mut XmlNode> {
        match self.stack.last() {
            Some(open) => self.pending[open.children_start..].last_mut(),
            None => self.nodes.last_mut(),
        }
    }

    fn on_general_ref(
        &mut self,
        name: &str,
        span: Range<usize>,
        entity_depth: usize,
    ) -> Result<(), XmlError> {
        if let Some(resolved) = xml_scan::predefined_or_char_reference(name) {
            let ch = resolved.map_err(|bad| self.syntax_span(span.clone(), bad.message()))?;
            self.push_text(ch.encode_utf8(&mut [0; 4]), &span)?;
            return Ok(());
        }
        if let Some(replacement) = self.entities.get(name).cloned() {
            if self.expanding.iter().any(|k| k.as_str() == name) {
                return Err(self.syntax_span(
                    span.clone(),
                    weavon_ast::join_text!("recursive entity &", name, ";"),
                ));
            }
            self.charge_entity_bytes(replacement.len())?;
            let key = text_from(name);
            self.expanding.push(key);
            let res = if replacement.contains('<') || replacement.contains('&') {
                self.parse_stream(&replacement, entity_depth + 1, Some(span))
            } else {
                self.push_text(&replacement, &span)
            };
            self.expanding.pop();
            return res;
        }
        if let Some(val) = self.lookup_entity(name)? {
            self.push_text(val, &span)?;
            return Ok(());
        }
        Err(self.unknown_entity(&span, name))
    }

    fn expand_attr_value(&mut self, raw: &str, span: &Range<usize>) -> Result<Text, XmlError> {
        if first_invalid_xml_char(raw).is_some() {
            return Err(self.syntax_span(span.clone(), "invalid XML 1.0 character in attribute"));
        }
        if !raw.contains('&') {
            return Ok(text_from(raw));
        }
        let mut out = String::with_capacity(raw.len());
        self.expand_attr_into(raw, span, 0, &mut out)?;
        Ok(out.into_text())
    }

    fn expand_attr_into(
        &mut self,
        raw: &str,
        span: &Range<usize>,
        depth: usize,
        out: &mut String,
    ) -> Result<(), XmlError> {
        if depth > MAX_ENTITY_DEPTH {
            return Err(XmlError::EntityBudget);
        }
        let mut rest = raw;
        while let Some(amp) = rest.find('&') {
            out.push_str(rest.at(..amp));
            let after_amp = rest.at(amp + 1..);
            let Some(semi) = after_amp.find(';') else {
                return Err(
                    self.syntax_span(span.clone(), "unterminated entity reference in attribute")
                );
            };
            let name = after_amp.at(..semi);
            rest = after_amp.at(semi + 1..);
            if let Some(resolved) = xml_scan::predefined_or_char_reference(name) {
                out.push(resolved.map_err(|bad| self.syntax_span(span.clone(), bad.message()))?);
            } else if let Some(replacement) = self.entities.get(name).cloned() {
                if self.expanding.iter().any(|k| k.as_str() == name) {
                    return Err(self.syntax_span(
                        span.clone(),
                        weavon_ast::join_text!("recursive entity &", name, ";"),
                    ));
                }
                self.charge_entity_bytes(replacement.len())?;
                if out.len().saturating_add(replacement.len()) > self.limits.max_attr_bytes {
                    return Err(XmlError::EntityBudget);
                }
                let key = text_from(name);
                self.expanding.push(key);
                let r = self.expand_attr_into(&replacement, span, depth + 1, out);
                self.expanding.pop();
                r?;
            } else if let Some(val) = self.lookup_entity(name)? {
                if out.len().saturating_add(val.len()) > self.limits.max_attr_bytes {
                    return Err(XmlError::EntityBudget);
                }
                if first_invalid_xml_char(val).is_some() {
                    return Err(
                        self.syntax_span(span.clone(), "invalid XML 1.0 character in attribute")
                    );
                }
                out.push_str(val);
            } else {
                return Err(self.unknown_entity(span, name));
            }
            if out.len() > self.limits.max_attr_bytes {
                return Err(XmlError::EntityBudget);
            }
        }
        out.push_str(rest);
        Ok(())
    }

    fn charge_entity_bytes(&mut self, added: usize) -> Result<(), XmlError> {
        self.entity_bytes = self.entity_bytes.saturating_add(added);
        if self.entity_bytes > self.limits.max_entity_bytes {
            return Err(XmlError::EntityBudget);
        }
        Ok(())
    }

    /// Checks that no two resolved attributes on the same start tag share the
    /// same `(ns_uri, local_name)` pair (XML Namespaces 1.0 §6.3).
    fn check_duplicate_resolved_attrs(
        &self,
        attrs: &[(QName, Text)],
        span: &Range<usize>,
    ) -> Result<(), XmlError> {
        if attrs.len() <= 1 {
            return Ok(());
        }
        if attrs.len() <= LINEAR_ATTR_CHECK_MAX {
            for i in 1..attrs.len() {
                let (name, _) = &attrs[i];
                let Some(ns) = &name.ns else {
                    continue;
                };
                for (prev, _) in &attrs[..i] {
                    if prev.ns.as_ref().is_some_and(|p_ns| p_ns == ns) && prev.local == name.local {
                        return Err(self.syntax_span(
                            span.clone(),
                            weavon_ast::join_text!("duplicated attribute ", name.local),
                        ));
                    }
                }
            }
        } else {
            let mut seen: Vec<(&str, &str)> = Vec::with_capacity(attrs.len());
            for (name, _) in attrs {
                let Some(ns) = name.ns.as_deref() else {
                    continue;
                };
                let key = (ns, name.local.as_str());
                match seen.binary_search(&key) {
                    Ok(_) => {
                        return Err(self.syntax_span(
                            span.clone(),
                            weavon_ast::join_text!("duplicated attribute ", name.local),
                        ));
                    }
                    Err(pos) => seen.insert_at(pos, key),
                }
            }
        }
        Ok(())
    }

    /// Resolves an attribute name that holds the raw name in `local`, as
    /// [`Parser::resolve_qname`] does. The local part stays in its buffer.
    fn resolve_attr_qname(
        &mut self,
        name: &mut QName,
        span: &Range<usize>,
    ) -> Result<(), XmlError> {
        if let Some(colon) = name.local.find(':') {
            let prefix = name.local.at(..colon);
            let local = name.local.at(colon + 1..);
            if prefix.is_empty() {
                return Err(self.syntax_span(span.clone(), "empty namespace prefix"));
            }
            if local.is_empty() {
                return Err(self.syntax_span(span.clone(), "empty attribute local name"));
            }
            if !self.fragment && local.contains(':') {
                return Err(self.syntax_span(span.clone(), "multiple colons in attribute name"));
            }
            let (p, ns) = self.resolve_prefix(prefix, span)?;
            name.ns = ns;
            name.prefix = Some(p);
            name.local.replace_range(..=colon, "");
        }
        Ok(())
    }

    /// Interns `prefix` and returns it with its current namespace URI, if
    /// any. Most names of a document use one prefix, so the last result
    /// is kept until a namespace binding changes.
    fn resolve_prefix(
        &mut self,
        prefix: &str,
        span: &Range<usize>,
    ) -> Result<(Arc<str>, Option<Arc<str>>), XmlError> {
        if let Some((p, ns, generation)) = &self.prefix_cache
            && *generation == self.ns_generation
            && **p == *prefix
        {
            if !self.fragment && ns.is_none() {
                return Err(self.syntax_span(
                    span.clone(),
                    weavon_ast::join_text!("undeclared namespace prefix '", prefix, "'"),
                ));
            }
            return Ok((Arc::clone(p), ns.clone()));
        }
        let p = self.intern(prefix)?;
        let ns = self
            .namespaces
            .iter()
            .find(|(k, _)| k.as_deref() == Some(p.as_ref()))
            .and_then(|(_, v)| v.last())
            .filter(|u| !u.is_empty())
            .cloned();
        if !self.fragment && ns.is_none() {
            return Err(self.syntax_span(
                span.clone(),
                weavon_ast::join_text!("undeclared namespace prefix '", prefix, "'"),
            ));
        }
        self.prefix_cache = Some((Arc::clone(&p), ns.clone(), self.ns_generation));
        Ok((p, ns))
    }

    /// Resolves an element name. Unprefixed attributes do not inherit the
    /// default namespace in XML, so [`Parser::resolve_attr_qname`] resolves them.
    fn resolve_qname(&mut self, raw: &str, span: &Range<usize>) -> Result<QName, XmlError> {
        let (prefix, ns, local) = match raw.split_once(':') {
            Some((prefix, local)) => {
                if prefix.is_empty() {
                    return Err(self.syntax_span(span.clone(), "empty namespace prefix"));
                }
                if prefix == "xmlns" {
                    return Err(self.syntax_span(
                        span.clone(),
                        "reserved 'xmlns' prefix is not allowed on an element name",
                    ));
                }
                if local.is_empty() {
                    return Err(self.syntax_span(span.clone(), "empty element local name"));
                }
                if !self.fragment && local.contains(':') {
                    return Err(self.syntax_span(span.clone(), "multiple colons in element name"));
                }
                let (p, ns) = self.resolve_prefix(prefix, span)?;
                (Some(p), ns, local)
            }
            None => {
                let ns = self
                    .namespaces
                    .iter()
                    .find(|(k, _)| k.is_none())
                    .and_then(|(_, v)| v.last())
                    .filter(|u| !u.is_empty())
                    .cloned();
                (None, ns, raw)
            }
        };
        Ok(QName {
            ns,
            prefix,
            local: text_from(local),
        })
    }
}
