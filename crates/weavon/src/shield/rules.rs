use super::{Channel, ShieldFinding, ShieldSeverity, Site, tables};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rule(u8);

#[derive(Clone, Copy)]
enum Code {
    Injection,
    HiddenChannel,
    ActiveContent,
    Incomplete,
}

impl Code {
    const fn as_str(self) -> &'static str {
        match self {
            Code::Injection => "W_SHIELD_INJECTION",
            Code::HiddenChannel => "W_SHIELD_HIDDEN_CHANNEL",
            Code::ActiveContent => "W_SHIELD_ACTIVE_CONTENT",
            Code::Incomplete => "W_SHIELD_INCOMPLETE",
        }
    }
}

const fn ends<const N: usize>(lengths: [usize; N]) -> [u16; N] {
    let mut ends = [0; N];
    let mut end = 0;
    let mut index = 0;
    while index < N {
        end += lengths[index];
        ends[index] = end as u16;
        index += 1;
    }
    ends
}

macro_rules! rules {
    ($($name:ident = $id:literal, $code:ident, $channel:ident, $subject:literal, $fix:literal;)*) => {
        #[allow(
            non_camel_case_types,
            clippy::upper_case_acronyms,
            reason = "each variant has the name of its rule constant"
        )]
        enum Index {
            $($name,)*
        }

        $(pub(crate) const $name: Rule = Rule(Index::$name as u8);)*

        pub(crate) const ALL: [Rule; [$($name),*].len()] = [$($name),*];

        const IDS: &str = concat!($($id),*);
        const TEXTS: [(&str, &str); ALL.len()] = [$(($id, $fix)),*];
        const ID_ENDS: [u16; ALL.len()] = ends([$($id.len()),*]);
        const CODES: [Code; ALL.len()] = [$(Code::$code),*];
        const CHANNELS: [Channel; ALL.len()] = [$(Channel::$channel),*];
    };
}

include!("../../data/shield/rules.rs");

#[derive(Clone, Copy)]
pub(crate) struct ConstRule {
    pub(crate) rule: Rule,
    id: &'static str,
    code: &'static str,
    channel: Channel,
    fix: &'static str,
}

impl ConstRule {
    pub(crate) const fn of(rule: Rule) -> ConstRule {
        let index = rule.0 as usize;
        let (id, fix) = TEXTS[index];
        ConstRule {
            rule,
            id,
            code: CODES[index].as_str(),
            channel: CHANNELS[index],
            fix,
        }
    }

    pub(crate) fn finding(
        self,
        severity: ShieldSeverity,
        site: &Site,
        snippet: String,
        message: String,
    ) -> ShieldFinding {
        ShieldFinding {
            rule_id: self.id,
            code: self.code,
            severity,
            channel: self.channel,
            part: site.part.clone(),
            locator: site.locator.clone(),
            byte_span: site.span,
            snippet,
            message,
            fix: self.fix.to_owned(),
        }
    }
}

pub(crate) const INCOMPLETE_RULE: ConstRule = ConstRule::of(INCOMPLETE);
pub(crate) const INCOMPLETE_CODE: &str = INCOMPLETE_RULE.code;

pub(crate) fn incomplete(site: &Site, snippet: String, message: String) -> ShieldFinding {
    INCOMPLETE_RULE.finding(ShieldSeverity::Low, site, snippet, message)
}

impl Rule {
    fn index(self) -> usize {
        usize::from(self.0)
    }

    pub(crate) fn id(self) -> &'static str {
        let start = self
            .index()
            .checked_sub(1)
            .and_then(|previous| ID_ENDS.get(previous))
            .map_or(0, |&end| usize::from(end));
        ID_ENDS
            .get(self.index())
            .and_then(|&end| IDS.get(start..usize::from(end)))
            .unwrap_or_default()
    }

    pub(crate) fn code(self) -> &'static str {
        CODES
            .get(self.index())
            .map_or(Code::Incomplete, |&code| code)
            .as_str()
    }

    pub(crate) fn channel(self) -> Channel {
        CHANNELS
            .get(self.index())
            .map_or(Channel::IncompleteInspection, |&channel| channel)
    }

    pub(crate) fn subject(self) -> &'static str {
        let (subject, _) = tables::rule_text(self.index());
        subject
    }

    pub(crate) fn fix(self) -> &'static str {
        let (_, fix) = tables::rule_text(self.index());
        fix
    }

    pub(crate) fn finding(
        self,
        severity: ShieldSeverity,
        site: &Site,
        snippet: String,
        message: String,
    ) -> ShieldFinding {
        ShieldFinding {
            rule_id: self.id(),
            code: self.code(),
            severity,
            channel: self.channel(),
            part: site.part.clone(),
            locator: site.locator.clone(),
            byte_span: site.span,
            snippet,
            message,
            fix: self.fix().to_owned(),
        }
    }
}
