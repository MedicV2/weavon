use weavon_layout::{Doc, Parts, Stream, Tape, doc_to_tape, remove_final_newline, tape_to_doc};
use weavon_templates::{Template, Val};

use super::Context;
use crate::error::{Error, Result};

const MIN_STREAMED_BODY_BYTES: usize = 8 << 20;

/// The body of a template that a writer adds in parts, laid out between
/// the parts of the template around it. [`Parts::is_empty`] sees only the
/// body.
pub struct TemplateBody {
    out: Stream,
    may_be_last: Doc,
    after: Doc,
    empty: bool,
}

impl Parts for TemplateBody {
    fn push(&mut self, doc: Doc) {
        if !doc.is_empty() {
            self.empty = false;
            let ready = std::mem::replace(&mut self.may_be_last, doc);
            self.out.push(ready);
        }
    }

    fn is_empty(&self) -> bool {
        self.empty
    }
}

impl Context {
    /// Renders template fields within the conversion limits.
    pub fn render_template(
        &self,
        template: &Template,
        fields: &weavon_templates::Context,
        width: Option<usize>,
    ) -> Result<String> {
        let (limit, work_limit) = self.template_limits();
        self.render_template_limited(template, fields, width, work_limit, limit)?
            .ok_or_else(output_limit_error)
    }

    /// Renders template fields within byte limits for the work and the
    /// output. Returns `Ok(None)` when the render passes a limit. Returns
    /// the error of [`Context::check_deadline`] when the cancel token or the
    /// deadline stops the render.
    pub fn render_template_limited(
        &self,
        template: &Template,
        fields: &weavon_templates::Context,
        width: Option<usize>,
        work_bytes: usize,
        output_bytes: usize,
    ) -> Result<Option<String>> {
        let output = template
            .render_doc_until(fields, work_bytes, || self.check_deadline().is_err())
            .and_then(|doc| doc.render_limited_with_stop(width, output_bytes, self.layout_stop()));
        self.check_deadline()?;
        Ok(output)
    }

    /// Renders template fields within the conversion limits, as
    /// [`Context::render_template`] does. A large body is laid out in parts,
    /// so the output of the template needs no layout of the whole body.
    pub fn render_template_owned(
        &self,
        template: &Template,
        mut fields: weavon_templates::Context,
        width: Option<usize>,
    ) -> Result<String> {
        let (_, work_limit) = self.template_limits();
        if let Some(Val::Simple(body)) = fields.get("body")
            && (MIN_STREAMED_BODY_BYTES..=work_limit).contains(&body.estimated_size())
            && let Some(Val::Simple(body)) = fields.0.remove("body")
        {
            if let Some(mut out) = self.template_body(template, &mut fields, width) {
                out.push_items(body);
                return self.finish_body(out);
            }
            fields.insert("body", Val::Simple(body));
        }
        self.render_template(template, &fields, width)
    }

    /// Renders template fields with the events of `body` as the value of
    /// `body`, unless `fields` has a body.
    pub fn render_template_body(
        &self,
        template: &Template,
        mut fields: weavon_templates::Context,
        mut body: Tape,
        width: Option<usize>,
    ) -> Result<String> {
        if fields.get("body").is_none() && !body.is_empty() {
            let (limit, work_limit) = self.template_limits();
            if let Some((before, after)) =
                template.render_around_until(&mut fields, "body", work_limit, || {
                    self.check_deadline().is_err()
                })
                && let Some(mut tape) = doc_to_tape(&before)
                && let Some(after) = doc_to_tape(&after)
            {
                body.remove_final_newline();
                tape.append(&body);
                tape.append(&after);
                let output = tape.render_limited_with_stop(width, limit, self.layout_stop());
                self.check_deadline()?;
                return output.ok_or_else(output_limit_error);
            }
        }
        fields
            .0
            .entry("body".to_owned())
            .or_insert_with(|| Val::Simple(tape_to_doc(&body)));
        self.render_template_owned(template, fields, width)
    }

    /// Starts a template whose body the writer adds in parts, or returns
    /// `None` when `fields` has a body or the template does not put the
    /// body in one place as it is.
    pub fn template_body(
        &self,
        template: &Template,
        fields: &mut weavon_templates::Context,
        width: Option<usize>,
    ) -> Option<TemplateBody> {
        let (limit, work_limit) = self.template_limits();
        let (before, after) = template.render_around_until(fields, "body", work_limit, || {
            self.check_deadline().is_err()
        })?;
        let mut out = Stream::limited(width, limit).with_stop(self.layout_stop());
        out.push(before);
        Some(TemplateBody {
            out,
            may_be_last: Doc::default(),
            after,
            empty: true,
        })
    }

    /// Lays out the rest of `body` and the template after it. Returns
    /// `None` for an empty body, because a condition on the body is false
    /// for it. The writer then renders the template without a body.
    pub fn finish_template_body(&self, body: TemplateBody) -> Result<Option<String>> {
        if body.empty {
            return Ok(None);
        }
        self.finish_body(body).map(Some)
    }

    fn finish_body(&self, mut body: TemplateBody) -> Result<String> {
        body.out.push(remove_final_newline(body.may_be_last));
        body.out.push(body.after);
        let output = body.out.finish_limited();
        self.check_deadline()?;
        output.ok_or_else(output_limit_error)
    }

    fn template_limits(&self) -> (usize, usize) {
        let limit = usize::try_from(self.limits.max_output_size).unwrap_or(usize::MAX);
        (limit, limit.saturating_mul(4))
    }
}

fn output_limit_error() -> Error {
    Error::App(crate::shared::text_from(
        "The template exceeds the output limit.",
    ))
}
