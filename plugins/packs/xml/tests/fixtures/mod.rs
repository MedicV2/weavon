#![allow(dead_code, reason = "each test program uses a part of the fixtures")]

pub(crate) use weavon_plugin_kit::testing::canonical_outline;

pub(crate) const DITA_TASK: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE task PUBLIC "-//OASIS//DTD DITA Task//EN" "task.dtd">
<task id="install">
  <title>Install the tool</title>
  <shortdesc>Put the tool on the computer.</shortdesc>
  <prolog>
    <author>Ana Ruiz</author>
    <critdates><created date="2026-11-02"/></critdates>
  </prolog>
  <taskbody>
    <context><p>Use a <b>clean</b> folder.</p></context>
    <steps>
      <step><cmd>Download the archive.</cmd></step>
      <step><cmd>Extract the archive.</cmd><info><p>Keep the folder names.</p></info></step>
    </steps>
    <result><p>The command <codeph>tool --version</codeph> runs.</p></result>
  </taskbody>
  <task id="verify">
    <title>Verify the tool</title>
    <taskbody>
      <steps><step><cmd>Read the <xref href="log.dita">log</xref>.</cmd></step></steps>
    </taskbody>
  </task>
</task>
"#;

pub(crate) const DITA_TASK_OUTLINE: &str = "\
meta author: [Ana Ruiz]
meta date: 2026-11-02
meta title: Install the tool
para: Put the tool on the computer.
para: Use a [b:clean] folder.
1. plain: Download the archive.
2. para: Extract the archive.
2. para: Keep the folder names.
para: The command `tool --version` runs.
h1#verify: Verify the tool
1. plain: Read the [log](log.dita).";

pub(crate) const DITA_REFERENCE: &str = r#"<reference id="options">
  <title>Options</title>
  <refbody>
    <properties>
      <prophead><proptypehd>Name</proptypehd><propvaluehd>Default</propvaluehd></prophead>
      <property><proptype>width</proptype><propvalue>80</propvalue></property>
    </properties>
    <section id="flags">
      <title>Flags</title>
      <dl>
        <dlentry><dt>--quiet</dt><dd>Print no messages.</dd></dlentry>
      </dl>
      <note>The flags are case-sensitive.</note>
      <codeblock>tool --quiet
tool --width 72</codeblock>
      <fig><title>Layout</title><image href="layout.png"><alt>Layout</alt></image></fig>
    </section>
  </refbody>
</reference>
"#;

pub(crate) const DITA_REFERENCE_OUTLINE: &str = "\
meta title: Options
th: Name | Default
td: width | 80
h1#flags: Flags
term: --quiet
: plain: Print no messages.
> para: The flags are case-sensitive.
code: tool --quiet\\ntool --width 72
h2: Layout
para: ![Layout](layout.png)";

pub(crate) const DITA_MAP: &str = r#"<?xml version="1.0"?>
<!DOCTYPE map PUBLIC "-//OASIS//DTD DITA Map//EN" "map.dtd">
<map title="User guide">
  <topicref href="install.dita" navtitle="Install">
    <topicref href="verify.dita"><topicmeta><navtitle>Verify</navtitle></topicmeta></topicref>
  </topicref>
  <topicgroup>
    <topicref href="options.dita"/>
  </topicgroup>
  <reltable><relrow><relcell><topicref href="install.dita"/></relcell></relrow></reltable>
</map>
"#;

pub(crate) const DITA_MAP_OUTLINE: &str = "\
meta title: User guide
- plain: [Install](install.dita)
- - plain: [Verify](verify.dita)
- plain: [options.dita](options.dita)";

pub(crate) const S1000D: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<dmodule xmlns:xlink="http://www.w3.org/1999/xlink">
  <identAndStatusSection>
    <dmAddress>
      <dmIdent>
        <dmCode modelIdentCode="BIKE" systemDiffCode="A" systemCode="DA1" subSystemCode="0"
          subSubSystemCode="0" assyCode="00" disassyCode="00" disassyCodeVariant="A"
          infoCode="520" infoCodeVariant="A" itemLocationCode="A"/>
        <language languageIsoCode="en" countryIsoCode="US"/>
        <issueInfo issueNumber="001" inWork="00"/>
      </dmIdent>
      <dmAddressItems>
        <issueDate year="2026" month="10" day="15"/>
        <dmTitle><techName>Brake pads</techName><infoName>Remove procedure</infoName></dmTitle>
      </dmAddressItems>
    </dmAddress>
  </identAndStatusSection>
  <content>
    <procedure>
      <preliminaryRqmts><reqCondGroup><noConds/></reqCondGroup></preliminaryRqmts>
      <mainProcedure>
        <proceduralStep>
          <warning><warningAndCautionPara>Let the brakes cool.</warningAndCautionPara></warning>
          <para>Remove the <emphasis emphasisType="em02">retaining</emphasis> pin.</para>
        </proceduralStep>
        <proceduralStep>
          <para>Install new pads. Refer to <dmRef><dmRefIdent><dmCode modelIdentCode="BIKE"
            systemDiffCode="A" systemCode="DA1" subSystemCode="0" subSubSystemCode="0"
            assyCode="00" disassyCode="00" disassyCodeVariant="A" infoCode="720"
            infoCodeVariant="A" itemLocationCode="A"/></dmRefIdent></dmRef>.</para>
        </proceduralStep>
      </mainProcedure>
      <closeRqmts><reqCondGroup><noConds/></reqCondGroup></closeRqmts>
    </procedure>
  </content>
</dmodule>
"#;

pub(crate) const S1000D_OUTLINE: &str = "\
meta date: 2026-10-15
meta identifier: DMC-BIKE-A-DA1-00-00-00A-520A-A
meta lang: en-US
meta subtitle: Remove procedure
meta title: Brake pads
1. > para: Let the brakes cool.
1. para: Remove the [i:retaining] pin.
2. plain: Install new pads. Refer to DMC-BIKE-A-DA1-00-00-00A-720A-A.";

pub(crate) const AKOMA_NTOSO: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<akomaNtoso xmlns="http://docs.oasis-open.org/legaldocml/ns/akn/3.0">
  <act name="act">
    <meta>
      <identification source="#source">
        <FRBRWork><FRBRthis value="/akn/xx/act/2026/7/!main"/><FRBRdate date="2026-03-01" name="enacted"/></FRBRWork>
      </identification>
    </meta>
    <preface><p><docTitle>Bicycle Lanes Act</docTitle></p></preface>
    <body>
      <chapter eId="chp_1">
        <num>Chapter 1</num>
        <heading>General</heading>
        <section eId="chp_1__sec_1">
          <num>1.</num>
          <heading>Scope</heading>
          <content><p>This Act applies to <i>public</i> roads.</p></content>
        </section>
      </chapter>
    </body>
  </act>
</akomaNtoso>
"##;

pub(crate) const AKOMA_NTOSO_OUTLINE: &str = "\
meta date: 2026-03-01
meta title: Bicycle Lanes Act
para: Bicycle Lanes Act
h1#chp_1: Chapter 1 General
h2#chp_1__sec_1: 1. Scope
para: This Act applies to [i:public] roads.";

pub(crate) const XBRL_INSTANCE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbrli:xbrl xmlns:xbrli="http://www.xbrl.org/2003/instance"
  xmlns:link="http://www.xbrl.org/2003/linkbase"
  xmlns:xlink="http://www.w3.org/1999/xlink"
  xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
  xmlns:iso4217="http://www.xbrl.org/2003/iso4217"
  xmlns:xbrldi="http://xbrl.org/2006/xbrldi"
  xmlns:dei="http://example.com/dei"
  xmlns:ex="http://example.com/ex">
  <link:schemaRef xlink:type="simple" xlink:href="ex.xsd"/>
  <xbrli:context id="FY2025">
    <xbrli:entity><xbrli:identifier scheme="http://example.com/id">0000123</xbrli:identifier></xbrli:entity>
    <xbrli:period><xbrli:startDate>2025-01-01</xbrli:startDate><xbrli:endDate>2025-12-31</xbrli:endDate></xbrli:period>
  </xbrli:context>
  <xbrli:context id="AtEnd">
    <xbrli:entity>
      <xbrli:identifier scheme="http://example.com/id">0000123</xbrli:identifier>
      <xbrli:segment><xbrldi:explicitMember dimension="ex:RegionAxis">ex:EuropeMember</xbrldi:explicitMember></xbrli:segment>
    </xbrli:entity>
    <xbrli:period><xbrli:instant>2025-12-31</xbrli:instant></xbrli:period>
  </xbrli:context>
  <xbrli:unit id="EUR"><xbrli:measure>iso4217:EUR</xbrli:measure></xbrli:unit>
  <xbrli:unit id="EURPerShare">
    <xbrli:divide>
      <xbrli:unitNumerator><xbrli:measure>iso4217:EUR</xbrli:measure></xbrli:unitNumerator>
      <xbrli:unitDenominator><xbrli:measure>xbrli:shares</xbrli:measure></xbrli:unitDenominator>
    </xbrli:divide>
  </xbrli:unit>
  <dei:EntityRegistrantName contextRef="FY2025">Example Cycles SE</dei:EntityRegistrantName>
  <dei:DocumentPeriodEndDate contextRef="FY2025">2025-12-31</dei:DocumentPeriodEndDate>
  <ex:Revenue contextRef="FY2025" unitRef="EUR" decimals="-3">1250000</ex:Revenue>
  <ex:Assets contextRef="AtEnd" unitRef="EUR" decimals="0">830000</ex:Assets>
  <ex:EarningsPerShare contextRef="FY2025" unitRef="EURPerShare" decimals="2">1.25</ex:EarningsPerShare>
  <ex:Goodwill contextRef="AtEnd" unitRef="EUR" xsi:nil="true"/>
  <ex:Officer>
    <ex:OfficerName contextRef="FY2025">Mia   Berg</ex:OfficerName>
  </ex:Officer>
  <link:footnoteLink xlink:type="extended"/>
</xbrli:xbrl>
"#;

pub(crate) const XBRL_INSTANCE_OUTLINE: &str = "\
meta date: 2025-12-31
meta title: Example Cycles SE
h1: Contexts
th: Context | Entity | Period | Dimensions
td: FY2025 | 0000123 | 2025-01-01/2025-12-31 |
td: AtEnd | 0000123 | 2025-12-31 | ex:RegionAxis=ex:EuropeMember
h1: Units
th: Unit | Measure
td: EUR | iso4217:EUR
td: EURPerShare | iso4217:EUR / xbrli:shares
h1: Facts
h2: FY2025: 2025-01-01/2025-12-31
th: Concept | Value | Unit | Decimals
td: dei:EntityRegistrantName | Example Cycles SE |  |
td: dei:DocumentPeriodEndDate | 2025-12-31 |  |
td: ex:Revenue | 1250000 | EUR | -3
td: ex:EarningsPerShare | 1.25 | EURPerShare | 2
td: ex:OfficerName | Mia Berg |  |
h2: AtEnd: 2025-12-31, ex:RegionAxis=ex:EuropeMember
th: Concept | Value | Unit | Decimals
td: ex:Assets | 830000 | EUR | 0
td: ex:Goodwill | nil | EUR |";

pub(crate) const IXBRL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"
  xmlns:ix="http://www.xbrl.org/2013/inlineXBRL"
  xmlns:ixt="http://www.xbrl.org/inlineXBRL/transformation/2020-02-12"
  xmlns:xbrli="http://www.xbrl.org/2003/instance"
  xmlns:iso4217="http://www.xbrl.org/2003/iso4217"
  xmlns:dei="http://example.com/dei"
  xmlns:ex="http://example.com/ex">
<head><title>Annual report 2025</title></head>
<body>
  <div style="display:none">
    <ix:header>
      <ix:hidden>
        <ix:nonNumeric name="dei:EntityRegistrantName" contextRef="FY2025">Example Cycles SE</ix:nonNumeric>
      </ix:hidden>
      <ix:resources>
        <xbrli:context id="FY2025">
          <xbrli:entity><xbrli:identifier scheme="http://example.com/id">0000123</xbrli:identifier></xbrli:entity>
          <xbrli:period><xbrli:startDate>2025-01-01</xbrli:startDate><xbrli:endDate>2025-12-31</xbrli:endDate></xbrli:period>
        </xbrli:context>
        <xbrli:unit id="EUR"><xbrli:measure>iso4217:EUR</xbrli:measure></xbrli:unit>
      </ix:resources>
    </ix:header>
  </div>
  <h1>Annual report</h1>
  <p>Revenue was EUR <ix:nonFraction name="ex:Revenue" contextRef="FY2025" unitRef="EUR" decimals="-3" scale="3" format="ixt:num-dot-decimal">1,250</ix:nonFraction> thousand.</p>
  <table>
    <tr><th>Item</th><th>2025</th></tr>
    <tr><td>Loss</td><td>(<ix:nonFraction name="ex:Loss" contextRef="FY2025" unitRef="EUR" decimals="0" sign="-" format="ixt:num-comma-decimal">12,5</ix:nonFraction>)</td></tr>
  </table>
  <ix:nonNumeric name="ex:Policy" contextRef="FY2025"><p>We report in euro.<ix:exclude> Page 4</ix:exclude></p></ix:nonNumeric>
</body>
</html>
"#;

pub(crate) const IXBRL_OUTLINE: &str = "\
meta title: Annual report 2025
h1: Annual report
para: Revenue was EUR [span.fact[name=ex:Revenue][contextRef=FY2025][unitRef=EUR][decimals=-3][scale=3][format=ixt:num-dot-decimal]:1,250] thousand.
th: Item | 2025
td: Loss | ([span.fact[name=ex:Loss][contextRef=FY2025][unitRef=EUR][decimals=0][sign=-][format=ixt:num-comma-decimal]:12,5])
para: We report in euro. Page 4
h1: Contexts
th: Context | Entity | Period | Dimensions
td: FY2025 | 0000123 | 2025-01-01/2025-12-31 |
h1: Units
th: Unit | Measure
td: EUR | iso4217:EUR
h1: Facts
h2: FY2025: 2025-01-01/2025-12-31
th: Concept | Value | Unit | Decimals
td: dei:EntityRegistrantName | Example Cycles SE |  |
td: ex:Revenue | 1250000 | EUR | -3
td: ex:Loss | -12.5 | EUR | 0
td: ex:Policy | We report in euro. |  |";

pub(crate) fn wide_topic(count: usize) -> String {
    format!(
        "<topic id=\"t\"><title>Wide</title><body><p>{}</p></body></topic>",
        "word ".repeat(count)
    )
}

pub(crate) fn deep_topic(depth: usize) -> String {
    format!(
        "<topic id=\"t\"><title>Deep</title><body><p>{}x{}</p></body></topic>",
        "<ph>".repeat(depth),
        "</ph>".repeat(depth)
    )
}

pub(crate) fn long_topic(bytes: usize) -> String {
    format!(
        "<topic id=\"t\"><title>Long</title><!--{}--></topic>",
        "x".repeat(bytes)
    )
}

pub(crate) fn wide_map(count: usize) -> String {
    format!(
        "<!DOCTYPE map PUBLIC \"-//OASIS//DTD DITA Map//EN\" \"map.dtd\"><map>{}</map>",
        "<topicref href=\"a.dita\"/>".repeat(count)
    )
}

pub(crate) fn xbrl_facts(count: usize) -> String {
    let facts: String = (0..count)
        .map(|at| format!("<ex:Fact{at} contextRef=\"c\">{at}</ex:Fact{at}>"))
        .collect();
    format!(
        "<xbrli:xbrl xmlns:xbrli=\"http://www.xbrl.org/2003/instance\" \
         xmlns:ex=\"http://example.com/ex\"><xbrli:context id=\"c\"><xbrli:period>\
         <xbrli:forever/></xbrli:period></xbrli:context>{facts}</xbrli:xbrl>"
    )
}

pub(crate) fn xbrl_long_fact(bytes: usize) -> String {
    format!(
        "<xbrli:xbrl xmlns:xbrli=\"http://www.xbrl.org/2003/instance\" \
         xmlns:ex=\"http://example.com/ex\"><ex:Note contextRef=\"c\">{}</ex:Note></xbrli:xbrl>",
        "ab ".repeat(bytes / 3)
    )
}

pub(crate) fn ixbrl_scale(scale: &str) -> String {
    format!(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" \
         xmlns:ix=\"http://www.xbrl.org/2013/inlineXBRL\"><body><p>\
         <ix:nonFraction name=\"ex:A\" contextRef=\"c\" scale=\"{scale}\">7</ix:nonFraction>\
         </p></body></html>"
    )
}

pub(crate) fn deep_sections(depth: usize) -> String {
    format!(
        "<topic id=\"t\"><title>Deep</title><body>{}<p>x</p>{}</body></topic>",
        "<section>".repeat(depth),
        "</section>".repeat(depth)
    )
}
