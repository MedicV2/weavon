use super::*;

/// The language names and file extensions that the highlighter of Pandoc
/// knows (`pandoc --list-highlight-languages`, and common extensions).
/// The first class of a code block that is in this list becomes the info
/// string of a fence when the format has no code attributes.
const LANGUAGES: &str = concat!(
    "abc\nabnf\nactionscript\nada\nadb\nadoc\nads\nagda\napache\nasciidoc\nasm\nasn1\nasp\nats\nawk\nbash",
    "\nbat\nbib\nbibtex\nboo\nc\nc++\ncabal\ncbl\ncc\ncfg\nchangelog\nclj\nclojure\ncmake\ncmd\ncob\ncobol\n",
    "coffee\ncoldfusion\ncomments\ncommonlisp\nconf\ncontext\ncpp\ncrystal\ncs\ncss\ncsv\ncurry\ncxx\nd",
    "\ndart\ndebiancontrol\ndefault\ndesktop\ndiff\ndjangotemplate\ndo\ndockerfile\ndosbat\ndot\ndoxy",
    "gen\ndoxygenlua\ndtd\neiffel\nel\nelixir\nelixireex\nelixirheex\nelm\nemail\nerl\nerlang\nex\nexs\n",
    "f\nf90\nf95\nfasm\nfortranfixed\nfortranfree\nfs\nfsharp\nfsx\ngap\ngcc\ngdscript\ngleam\nglsl\ngnu",
    "assembler\ngo\ngpr\ngql\ngradle\ngraphql\ngroovy\nh\nhaml\nhamlet\nhaskell\nhaxe\nhh\nhpp\nhs\nhtm\nh",
    "tml\nhx\nidl\nidr\nidris\nini\nisocpp\nj\njava\njavadoc\njavascript\njavascriptreact\njinja\njira\n",
    "jl\njs\njson\njsp\njsx\njulia\nk\nkotlin\nkt\nl\nlatex\nless\nlex\nlhs\nlilypond\nlisp\nliteratecurry",
    "\nliteratehaskell\nll\nllvm\nlogfile\nls\nlua\nm\nm4\nmakefile\nmandoc\nmarkdown\nmathematica\nmat",
    "lab\nmaxima\nmd\nmediawiki\nmermaid\nmeson\nmetafont\nmips\nmk\nml\nmli\nmm\nmodelines\nmodula2\nmo",
    "dula3\nmonobasic\nmustache\nnasm\nnginx\nnim\nninja\nnix\nnoweb\nobjectivec\nobjectivecpp\nocaml",
    "\nocamllex\nocamlyacc\noctave\nodin\nopencl\norg\norgmode\np6\npas\npascal\npatch\nperl\nphp\npike\n",
    "pl\npm\npod\npostscript\npovray\npowershell\npp\npro\nprolog\nprotobuf\nps1\npure\npurebasic\npure",
    "script\npurs\npy\npython\nq\nqmd\nqml\nquarto\nr\nracket\nraku\nrb\nrdoc\nrelaxng\nrelaxngcompact\nr",
    "est\nrhtml\nrkt\nrmarkdown\nrmd\nroff\nrs\nrst\nrtf\nruby\nrust\ns\nsas\nsass\nscala\nscheme\nsci\nscm",
    "\nscss\nsed\nsgml\nsh\nsml\nsparql\nspdxcomments\nsql\nsqlmysql\nsqlpostgresql\nstan\nstata\nsty\ns",
    "v\nsvg\nswift\nsystemverilog\ntcl\ntcsh\nterraform\ntex\ntexinfo\ntextile\ntf\ntlaplus\ntodo\ntoml",
    "\nts\ntsx\ntyp\ntypescript\ntypst\nverilog\nvhd\nvhdl\nvue\nwiki\nxml\nxorg\nxsl\nxslt\nxul\ny\nyacc\ny",
    "aml\nyml\nyy\nzig\nzsh",
);

/// Returns `true` when the class names a language that the highlighter knows.
fn is_language(class: &str) -> bool {
    LANGUAGES
        .split('\n')
        .any(|lang| lang.eq_ignore_ascii_case(class))
}
pub(super) enum CodeForm {
    Indented,
    BirdTrack,
    Fence(char),
}

impl W<'_> {
    pub(super) fn code_form(&self, attr: &Attr) -> CodeForm {
        // MDX has no indented code blocks, and a fence is clearer for a
        // language model: the native dialects always use a fence.
        if self.variant == Variant::Markua || self.dialect != crate::Dialect::Standard {
            return CodeForm::Fence('`');
        }
        if self.has(Extension::LiterateHaskell)
            && attr.classes.iter().any(|class| class == "haskell")
            && attr.classes.iter().any(|class| class == "literate")
        {
            return CodeForm::BirdTrack;
        }
        if attr.is_empty() {
            CodeForm::Indented
        } else if self.variant == Variant::Commonmark || self.has(Extension::BacktickCodeBlocks) {
            CodeForm::Fence('`')
        } else if self.has(Extension::FencedCodeBlocks) {
            CodeForm::Fence('~')
        } else {
            CodeForm::Indented
        }
    }

    pub(crate) fn code_block(&self, attr: &Attr, text: &str) -> Doc {
        let fence_char = match self.code_form(attr) {
            CodeForm::Indented => {
                if text.is_empty() {
                    return blankline();
                }
                let pad = " ".repeat(crate::run_length(self.opts.tab_stop));
                let lines: Vec<String> = text
                    .split('\n')
                    .map(|line| {
                        if line.is_empty() {
                            String::new()
                        } else {
                            weavon_ast::join_text!(pad, line)
                        }
                    })
                    .collect();
                return literal(lines.join("\n")) + blankline();
            }
            CodeForm::BirdTrack => {
                let text = text.strip_suffix('\n').unwrap_or(text);
                return weavon_layout::prefixed("> ", literal(text)) + blankline();
            }
            CodeForm::Fence(delimiter) => delimiter,
        };
        // Only a line of fence characters alone could close the fence.
        let run = text
            .split('\n')
            .map(|line| line.trim_matches(is_haskell_space))
            .filter(|line| line.chars().all(|c| c == fence_char))
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        let length = (run + 1).max(3);
        let fence: Text = std::iter::repeat_n(fence_char, length).collect();
        let attr_ext = self.has(Extension::FencedCodeAttributes) || self.has(Extension::Attributes);
        let info = if self.variant == Variant::Markua {
            String::new()
        } else if attr_ext {
            if attr.id.is_empty() && attr.attributes.is_empty() && attr.classes.len() == 1 {
                weavon_ast::join_text!(" ", attr.classes[0])
            } else {
                weavon_ast::join_text!(" ", self.attr_text(&self.prefixed(attr)))
            }
        } else {
            // A known language comes after a space. Another class is
            // written with no space, as Pandoc does.
            match attr.classes.iter().find(|class| is_language(class)) {
                Some(language) => weavon_ast::join_text!(" ", language),
                None => attr
                    .classes
                    .first()
                    .map(|c| c.to_string())
                    .unwrap_or_default(),
            }
        };
        let attributes = if self.variant == Variant::Markua {
            blankline()
                + self
                    .markua_attrs(attr, "", "")
                    .map_or_else(empty, |attrs| literal(attrs) + cr())
        } else {
            empty()
        };
        attributes
            + literal(weavon_ast::join_text!(fence, info))
            + cr()
            + literal(text)
            + cr()
            + literal(fence)
            + blankline()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_table_matches_pre_pack_fingerprint() {
        let langs: Vec<&str> = LANGUAGES.split('\n').collect();
        assert!(langs.windows(2).all(|pair| pair[0] < pair[1]));
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for s in langs {
            assert!(is_language(s), "{s}");
            assert!(is_language(&s.to_ascii_uppercase()), "{s}");
            for byte in s.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0x58a5_efe3_6416_115f);
        for miss in ["", "notalang", "rust2", "zzz"] {
            assert!(!is_language(miss), "{miss}");
        }
    }
}
