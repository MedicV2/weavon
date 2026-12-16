use super::Case;

pub(super) const CASES: &[Case] = &[
    (
        r#"rmarkdown/w10-probe"#,
        r#"rmarkdown"#,
        false,
        r#"---
title: "Report"
output: html_document
---

# Heading

Some *emphasis* and `inline` code with `r 1 + 1`.

```{r setup, echo=FALSE}
library(ggplot2)
x <- c(1, 2, 3)  # comment
```

```{python}
def f(x): return x
```

```bash
echo hi
```"#,
        r#"--	---

fu	title
kw	:
at	 
st	"Report"

fu	output
kw	:
at	 html_document

--	---


fu	# Heading


--	Some *emphasis* and 
in	`inline`
--	 code with 
re	`r
--	 
dv	1
--	 
sc	+
--	 
dv	1
re	`
--	.


re	```{r setup, echo=FALSE}

fu	library
--	(ggplot2)

--	x 
ot	<-
--	 
fu	c
--	(
dv	1
--	, 
dv	2
--	, 
dv	3
--	)  
co	# comment

re	```


in	```{python}

in	def f(x): return x

in	```


in	```bash

bu	echo
--	 hi

in	```

"#,
    ),
    (
        r#"quarto/w10-probe"#,
        r#"quarto"#,
        false,
        r#"---
title: "Doc"
format: html
---

## Section {#sec-a}

Text with @fig-a and `{python} 1+1`.

```{python}
#| label: fig-a
import numpy as np
x = np.arange(3)
```

```{r}
y <- 1
```

::: {.callout-note}
Note.
:::"#,
        r#"--	---

fu	title
kw	:
at	 
st	"Doc"

fu	format
kw	:
at	 html

--	---


fu	## Section {#sec-a}


--	Text with @fig-a and 
re	`{python}
--	 
dv	1
op	+
dv	1
re	`
--	.


re	```{python}

co	#| label: fig-a

im	import
--	 numpy 
im	as
--	 np

--	x 
op	=
--	 np.arange(
dv	3
--	)

re	```


re	```{r}

--	y 
ot	<-
--	 
dv	1

re	```


--	::: {.callout-note}

--	Note.

--	:::

"#,
    ),
    (
        r#"vue/w10-probe"#,
        r#"vue"#,
        false,
        r#"<template>
  <div :class="{ active: isActive }" @click="toggle">{{ message }}</div>
</template>

<script setup lang="ts">
import { ref } from 'vue'
const message = ref('Hello')
function toggle() { return 1 }
</script>

<style scoped>
.active { color: red; }
</style>"#,
        r#"dt	<
kw	template
dt	>

--	  
dt	<
kw	div
ot	 :class
op	=
st	"{ active: isActive }"
ot	 @click
op	=
st	"toggle"
dt	>
--	{{ message }}
dt	</
kw	div
dt	>

dt	</
kw	template
dt	>


dt	<
kw	script
ot	 setup lang=
st	"ts"
dt	>

im	import
--	 { ref } 
im	from
--	 
st	'vue'

kw	const
--	 message 
op	=
--	 
fu	ref
--	(
st	'Hello'
--	)

kw	function
--	 
fu	toggle
--	() { 
cf	return
--	 
dv	1
--	 }

dt	</
kw	script
dt	>


dt	<
kw	style
ot	 scoped
dt	>

fu	.active
--	 { 
kw	color
ch	:
--	 
cn	red
op	;
--	 }

dt	</
kw	style
dt	>

"#,
    ),
    (
        r#"bibtex/w10-probe"#,
        r#"bibtex"#,
        false,
        r#"% comment TODO
@string{jgm = "John MacFarlane"}
@preamble{"\newcommand{\noop}[1]{}"}
@article{doe2020,
  author    = {Doe, John and Smith, Jane},
  title     = "A {Title} with \emph{markup}",
  journal   = jgm # " Journal",
  year      = 2020,
  volume    = {12},
  pages     = {1--10},
  doi       = {10.1000/xyz},
}
@Book{key:2,
  editor = {Ed},
  note = {Nested {braces} here}
}
@comment{ignored entry}
Free text outside entries."#,
        r#"co	% comment TODO

fu	@string
--	{jgm = "John MacFarlane"}

fu	@preamble
--	{"
ch	\\newcommand
--	{
ch	\\noop
--	}[1]{}"}

va	@article
--	{
ot	doe2020
--	,

--	  
dt	author
--	    = {Doe, John and Smith, Jane},

--	  
dt	title
--	     = "
st	A {Title} with 
ch	\\emph
st	{markup}
--	",

--	  
dt	journal
--	   = 
st	jgm
--	 # "
st	 Journal
--	",

--	  
dt	year
--	      = 2020,

--	  
dt	volume
--	    = {12},

--	  
dt	pages
--	     = {1--10},

--	  
dt	doi
--	       = {10.1000/xyz},

--	}

va	@Book
--	{
ot	key:2
--	,

--	  
dt	editor
--	 = {Ed},

--	  
dt	note
--	 = {Nested {braces} here}

--	}

co	@comment{ignored entry}

co	Free text outside entries.

"#,
    ),
    (
        r#"xslt/w10-probe"#,
        r#"xslt"#,
        false,
        r#"<?xml version="1.0"?>
<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <!-- comment -->
  <xsl:template match="/root">
    <out><xsl:value-of select="concat(@a, ' ', count(item))"/></out>
    <xsl:if test="$x &gt; 1"><b>{$x}</b></xsl:if>
  </xsl:template>
</xsl:stylesheet>"#,
        r#"fu	<?
kw	xml
ot	 version=
st	"1.0"
fu	?>

kw	<
bu	xsl:stylesheet
ot	 version=
st	"1.0"
ot	 xmlns:xsl=
st	"http://www.w3.org/1999/XSL/Transform"
kw	>

--	  
co	<!-- comment -->

--	  
kw	<
bu	xsl:template
ot	 match=
va	"/root"
kw	>

--	    
kw	<out><
bu	xsl:value-of
ot	 select=
va	"concat(@a, 
st	' '
va	, count(item))"
kw	/></out>

--	    
kw	<
bu	xsl:if
ot	 test=
va	"$x 
dv	&gt;
va	 1"
kw	><b>
--	{$x}
kw	</b></
bu	xsl:if
kw	>

--	  
kw	</
bu	xsl:template
kw	>

kw	</
bu	xsl:stylesheet
kw	>

"#,
    ),
    (
        r#"dtd/w10-probe"#,
        r#"dtd"#,
        false,
        r#"<!-- TODO: DTD -->
<?xml version="1.0"?>
<!DOCTYPE menu [
<!ELEMENT menu (item+, note?)>
<!ELEMENT item (#PCDATA | code)*>
<!ELEMENT code ANY>
<!ELEMENT note EMPTY>
<!ATTLIST item id ID #REQUIRED
               refs IDREFS #IMPLIED
               kind (hot|cold) "hot"
               mode CDATA #FIXED 'a &amp; b'>
<!ENTITY url "https://example.invalid/">
<!ENTITY % common SYSTEM "common.dtd">
%common;
<!NOTATION png PUBLIC "image/png">
<!ENTITY icon SYSTEM "icon.png" NDATA png>
<![INCLUDE[
<!ELEMENT included EMPTY>
]]>
<![IGNORE[ arbitrary <text> ]]>
]>"#,
        r#"co	<!-- 
al	TODO
co	: DTD -->

kw	<?xml
--	 version="1.0"
kw	?>

--	<!DOCTYPE menu [

dt	<!ELEMENT
--	 
fu	menu
--	 
dv	(
fu	item
fl	+
dv	,
--	 
fu	note
fl	?
dv	)
dt	>

dt	<!ELEMENT
--	 
fu	item
--	 
dv	(
kw	#PCDATA
--	 
dv	|
--	 
fu	code
dv	)
fl	*
dt	>

dt	<!ELEMENT
--	 
fu	code
--	 
kw	ANY
dt	>

dt	<!ELEMENT
--	 
fu	note
--	 
kw	EMPTY
dt	>

dt	<!ATTLIST
--	 
fu	item
--	 
fu	id
--	 
kw	ID
--	 
kw	#REQUIRED

--	               
fu	refs
--	 
kw	IDREFS
--	 
kw	#IMPLIED

--	               
fu	kind
--	 
dv	(
fu	hot
dv	|
fu	cold
dv	)
--	 
st	"hot"

--	               
fu	mode
--	 
kw	CDATA
--	 
kw	#FIXED
--	 
st	'a 
dv	&amp;
st	 b'
dt	>

dt	<!ENTITY
--	 
fu	url
--	 
st	"https://example.invalid/"
dt	>

dt	<!ENTITY
--	 
dv	% 
fu	common
--	 
kw	SYSTEM
--	 
st	"common.dtd"
dt	>

dv	%common;

dt	<!NOTATION
--	 
fu	png
--	 
kw	PUBLIC
--	 
st	"image/png"
dt	>

dt	<!ENTITY
--	 
fu	icon
--	 
kw	SYSTEM
--	 
st	"icon.png"
--	 
kw	NDATA
--	 
fu	png
dt	>

cf	<![INCLUDE[

dt	<!ELEMENT
--	 
fu	included
--	 
kw	EMPTY
dt	>

cf	]]>

cf	<![IGNORE[
--	 arbitrary <text> 
cf	]]>

--	]>

"#,
    ),
    (
        r#"javadoc/w10-probe"#,
        r#"javadoc"#,
        false,
        r#"/**
 * TODO: Document {@code List<String>} and {@literal <tag>}.
 * A {@link java.util.List#add(Object) label} and {@linkplain String text}.
 * {@value #MAX} {@inheritDoc} {@index term} {@snippet : int x = 1; }
 * <p class="intro">HTML &amp; <b>bold</b>.</p>
 * @param <T> element type
 * @param input the value
 * @return result
 * @throws IllegalArgumentException when invalid
 * @exception IOException when absent
 * @see "A document"
 * @see java.lang.String#length()
 * @since 1.0
 * @author Name
 * @deprecated use {@link Example#other()} instead
 * @unknown custom tag
 */
@param input Outside a comment
{@code outside}"#,
        r#"co	/**

--	 
co	*
--	 
al	TODO
co	:
--	 Document 
an	{@code List<String>}
--	 and 
an	{@literal <tag>}
co	.

--	 
co	*
--	 A 
an	{@link
--	 java
an	.
--	util
an	.
--	List
an	#
--	add
an	(
--	Object
an	)
--	 label
an	}
--	 and 
an	{@linkplain
--	 String text
an	}
co	.

--	 
co	*
--	 
an	{@value
--	 
an	#
--	MAX
an	}
--	 
an	{@inheritDoc}
--	 
co	{@
--	index term
co	}
--	 
co	{@
--	snippet 
co	:
--	 int x 
co	=
--	 
co	1;
--	 
co	}

--	 
co	*
--	 
dt	<
kw	p
ot	 class
op	=
st	"intro"
dt	>
--	HTML 
dv	&amp;
--	 
dt	<
kw	b
dt	>
--	bold
dt	</
kw	b
dt	>
co	.
dt	</
kw	p
dt	>

--	 
co	*
--	 
an	@param
co	 
an	<T>
co	 
--	element type

--	 
co	*
--	 
an	@param
co	 
an	input
co	 
--	the value

--	 
co	*
--	 
an	@return
--	 result

--	 
co	*
--	 
an	@throws
co	 
an	IllegalArgumentException
co	 
--	when invalid

--	 
co	*
--	 
an	@exception
co	 
an	IOException
co	 
--	when absent

--	 
co	*
--	 
an	@see
--	 
an	"
--	A document
an	"

--	 
co	*
--	 
an	@see
--	 java
an	.
--	lang
an	.
--	String
an	#
--	length
an	()

--	 
co	*
--	 
an	@since
--	 
co	1.0

--	 
co	*
--	 
an	@author
--	 Name

--	 
co	*
--	 
an	@deprecated
--	 use 
an	{@link
--	 Example
an	#
--	other
an	()}
--	 instead

--	 
co	*
--	 
co	@
--	unknown custom tag

--	 
co	*/

--	@param input Outside a comment

--	{@code outside}

"#,
    ),
    (
        r#"rhtml/w10-probe"#,
        r#"rhtml"#,
        false,
        r#"<!DOCTYPE html>
<!-- TODO: HTML -->
<%# ERB comment %>
<section class="<%= css_class %>">
  <% if user %>
    <p><%= user.name %></p>
    <%= "Hello #{user.name}" %>
    <%- items.each do |item| -%>
      <%= item %>
    <% end %>
  <% else %>
    <p>Guest &amp; friend</p>
  <% end %>
  <%%= escaped %>
</section>
<script>const n = <%= count %>;</script>
<style>.card { color: red; }</style>"#,
        r#"dt	<!DOCTYPE 
--	html
dt	>

co	<!-- 
al	TODO
co	: HTML -->

dt	<%
ex	# 
cn	ERB
ex	 comment 
dt	%>

kw	<section
--	 
er	class
ot	=
st	"
dt	<%=
ex	 css_class 
dt	%>
st	"
kw	>

--	  
dt	<%
ex	 
kw	if
ex	 user 
dt	%>

--	    
kw	<p>
dt	<%=
ex	 user
at	.name
ex	 
dt	%>
kw	</p>

--	    
dt	<%=
ex	 
st	"Hello 
sc	#{
--	user
at	.name
sc	}
st	"
ex	 
dt	%>

--	    
dt	<%-
ex	 items
at	.each
ex	 
kw	do
ex	 
ch	|
ex	item
ch	|
ex	 
dt	-%>

--	      
dt	<%=
ex	 item 
dt	%>

--	    
dt	<%
ex	 
kw	end
ex	 
dt	%>

--	  
dt	<%
kw	 else 
dt	%>

--	    
kw	<p>
--	Guest 
dv	&amp;
--	 friend
kw	</p>

--	  
dt	<%
ex	 
kw	end
ex	 
dt	%>

--	  
dt	<%
ch	%=
ex	 escaped 
dt	%>

kw	</section>

kw	<script>const
--	 n 
op	=
--	 
dt	<%=
ex	 count 
dt	%>
op	;
kw	</script>

kw	<style>
fu	.card
--	 { 
kw	color
ch	:
--	 
cn	red
op	;
--	 }
kw	</style>

"#,
    ),
    (
        r#"hamlet/w10-probe"#,
        r#"hamlet"#,
        false,
        r#"$doctype 5
$# TODO: template comment
<div .notice #main data-name=#{name}>
  $if visible
    <p>#{name} &amp; _{MsgHello}
  $elseif pending
    <a href=@{HomeR}>Home
  $else
    ^{fallback}
  $forall item <- items
    <span>#{item}
  $maybe n <- number
    <strong>#{n}
  $nothing
    <em>none
  $with item <- first
    <p :enabled:.active>#{item}
  $case choice
    $of Just value
      <a href=@?{(SearchR, params)}>#{value}
    $of Nothing
      <p>No match
  <input disabled>
  <div *{attrs}>
<!-- HTML comment -->
<script>const n = 1;</script>
<style>.notice { color: red; }</style>"#,
        r#"kw	$
er	doctype
--	 
er	5

kw	$
er	#
--	 
er	TODO:
--	 
er	template
--	 
er	comment

kw	<div 
st	.notice
kw	 
er	#main
kw	 
er	data-name=#{name}
kw	>

--	  
kw	$
er	if
--	 
er	visible

--	    
kw	<p>#{
--	name
kw	}
--	 &amp; 
kw	_{
dt	MsgHello
kw	}

--	  
kw	$
er	elseif
--	 
er	pending

--	    
kw	<a 
er	href=@{HomeR}
kw	>
--	Home

--	  
kw	$
er	else

--	    
kw	^{
--	fallback
kw	}

--	  
kw	$
er	forall
--	 
er	item
--	 
er	<-
--	 
er	items

--	    
kw	<span>#{
--	item
kw	}

--	  
kw	$
er	maybe
--	 
er	n
--	 
er	<-
--	 
er	number

--	    
kw	<strong>#{
--	n
kw	}

--	  
kw	$
er	nothing

--	    
kw	<em>
--	none

--	  
kw	$
er	with
--	 
er	item
--	 
er	<-
--	 
er	first

--	    
kw	<p 
er	:enabled:
st	.active
kw	>#{
--	item
kw	}

--	  
kw	$
er	case
--	 
er	choice

--	    
kw	$
er	of
--	 
er	Just
--	 
er	value

--	      
kw	<a 
er	href=@?{(SearchR,
kw	 
er	params)}
kw	>#{
--	value
kw	}

--	    
kw	$
er	of
--	 
er	Nothing

--	      
kw	<p>
--	No match

--	  
kw	<input 
er	disabled
kw	>

--	  
kw	<div 
er	*{attrs}
kw	>

--	<!-- HTML comment -->

kw	<script>
--	const n = 1;</script>

kw	<style>
--	.notice { color: red; }</style>

"#,
    ),
    (
        r#"haml/w10-probe"#,
        r#"haml"#,
        false,
        r##"!!!
-# TODO: Haml comment
/ HTML comment
%section#main.notice{class: css_class}
  %p(title="A title") Hello #{user.name}
  %p= user.name
  %p!= raw_html
  %p&= escaped_html
  - if user
    = "Hello #{user.name}"
  - else
    .empty Guest
  %input{disabled: true}/
  %a(href="/home")> Home
  :plain
    No interpolation here
  :javascript
    const name = "#{user.name}";
  :css
    .notice { color: red; }
  :markdown
    # Heading
  :escaped
    <b>Literal</b>"##,
        r##"dt	!!!

co	-# TODO: Haml comment

co	/ HTML comment

kw	%section
fl	#main.notice
pp	{
wa	class:
--	 css_class
pp	}

--	  
kw	%p
pp	(
--	title
op	=
st	"A title"
pp	)
--	 Hello 
sc	#{
--	user
at	.name
sc	}

--	  
kw	%p=
--	 user
at	.name

--	  
kw	%p!=
--	 raw_html

--	  
kw	%p&=
--	 escaped_html

--	  
kw	-
--	 
cf	if
--	 user

--	    
kw	=
--	 
st	"Hello 
sc	#{
--	user
at	.name
sc	}
st	"

--	  
kw	-
--	 
cf	else

--	    
dv	.empty
--	 Guest

--	  
kw	%input
pp	{
wa	disabled:
--	 
dv	true
pp	}
kw	/

--	  
kw	%a
pp	(
--	href
op	=
st	"/home"
pp	)
kw	>
--	 Home

ot	  :plain

--	    No interpolation here

ot	  :javascript

--	    const name = "#{user.name}";

ot	  :css

--	    
fu	.notice
--	 { 
kw	color
ch	:
--	 
cn	red
op	;
--	 }

ot	  :markdown

--	    # Heading

ot	  :escaped

--	    <b>Literal</b>

"##,
    ),
    (
        r#"orgmode/w10-hamlet"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC hamlet
<p>WaveTenProbeMarker #{name}
$if visible
  <b>Yes
#+END_SRC"#,
        r#"in	#+BEGIN_SRC h
--	amlet

op	<
--	p
op	>
--	WaveTenProbeMarker #
op	{
--	name
op	}

--	$if visible

--	  
op	<
--	b
op	>
--	Yes

in	#+END_SRC

"#,
    ),
    (
        r#"orgmode/w10-matlab"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC matlab
WaveTenProbeMarker = zeros(2);
disp('ready')
#+END_SRC"#,
        r#"in	#+BEGIN_SRC matlab

va	WaveTenProbeMarker
--	 
op	=
--	 
va	zeros
--	(
fl	2
--	)
op	;

va	disp
--	(
ss	'ready'
--	)

in	#+END_SRC

"#,
    ),
    (
        r#"orgmode/w10-ruby"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC ruby
WaveTenProbeMarker = 42
puts "ready"
#+END_SRC"#,
        r#"in	#+BEGIN_SRC ruby

dt	WaveTenProbeMarker
--	 
op	=
--	 
dv	42

fu	puts
--	 
st	"ready"

in	#+END_SRC

"#,
    ),
    (
        r#"orgmode/w10-rhtml"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC rhtml
<p><%= WaveTenProbeMarker %></p>
#+END_SRC"#,
        r#"in	#+BEGIN_SRC rhtml

--	<p><%= WaveTenProbeMarker %></p>

--	#+END_SRC

"#,
    ),
    (
        r#"orgmode/w10-erb"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC erb
<p><%= WaveTenProbeMarker %></p>
#+END_SRC"#,
        r#"in	#+BEGIN_SRC erb

kw	<p>
dt	<%=
ex	 
dt	WaveTenProbeMarker
ex	 
dt	%>
kw	</p>

in	#+END_SRC

"#,
    ),
    (
        r#"verilog/directives-and-labels"#,
        r#"verilog"#,
        false,
        r#"`define S "str" <x.h> /* c */ y // c
`ifdef A
  `include "a.vh"
`define A \
  x + 1
x = 1 \
y = 2;
IDLE, BUSY: s <= 1;
  next_state : x = 8'b10xz?? + 8'B1 + 'o78 + 1_000 + 12_3.4_5 + 1e3 + #1_0;
begin : ( x
fork :	b c
case (x) a : b; endcase
wire (strong0, weak1) w = a * b;
u1 (.a(b), .c(d)); a.b.c; obj.f(1); foo (x); $fopen("f"); $1;
s = "\0777\08\x4111\X41\8\101\a\?\e";
t = "line \
next";
primitive p(o, a); endprimitive"#,
        r#"pp	`define S 
fl	"str"
pp	 
fl	<x.h>
pp	 
co	/* c */
pp	 y 
co	// c

pp	`ifdef A

--	  
pp	`include
--	 
st	"a.vh"

pp	`define A \\

--	  x + 1

--	x 
op	=
--	 
dv	1
--	 \\

--	y 
op	=
--	 
dv	2
op	;

dv	IDLE, BUSY:
--	 s 
op	<=
--	 
dv	1
op	;

--	  
dv	next_state :
--	 x 
op	=
--	 
bn	8'b10xz
op	??
--	 
op	+
--	 
dv	8
--	'B1 
op	+
--	 
bn	'o7
--	8 
op	+
--	 
dv	1
--	_000 
op	+
--	 
dv	12
--	_3.
dv	4
--	_5 
op	+
--	 
dv	1
--	e3 
op	+
--	 
bn	#1_0
op	;

cf	begin :
dt	 ( x

cf	fork :
dt	\tb
--	 c

cf	case
--	 
op	(
--	x
op	)
--	 a 
op	:
--	 b
op	;
--	 
cf	endcase

dt	wire
--	 
op	(
bn	strong0
op	,
--	 
bn	weak1
op	)
--	 w 
op	=
--	 a * b
op	;

fu	u1
--	 
op	(
at	.a
op	(
--	b
op	),
--	 
at	.c
op	(
--	d
op	));
--	 a
at	.b.c
op	;
--	 obj
at	.f
op	(
dv	1
op	);
--	 
fu	foo
--	 
op	(
--	x
op	);
--	 
bu	$fopen
op	(
st	"f"
op	);
--	 $1
op	;

--	s 
op	=
--	 
st	"
ch	\\0777\\0
st	8
ch	\\x4111\\X41
st	\\8\\101
ch	\\a\\?\\e
st	"
op	;

--	t 
op	=
--	 
st	"line \\

--	next";

--	primitive 
fu	p
op	(
--	o
op	,
--	 a
op	);
--	 endprimitive

"#,
    ),
    (
        r#"systemverilog/directives-and-imports"#,
        r#"systemverilog"#,
        false,
        r#"`foo a(b) 1 // c
`foo x \
y + 1;
`timescale 1ns/1ps
  `bar 2
import pkg::*; wire x;
import "DPI-C" pure function int g(); wire
import"DPI-C" x
export a::*; wire y;
always begin : ( x end
deassign x; defparam y; randomize(data); #1step 1s int'(y) 3'(x)
x .b ..c {.a [.a (.a(b), .c(d)) a.b(c) $.ab
s = "a\
b" + 1;
module m #(parameter type T = logic) (interface.mp bus); endmodule : m"#,
        r#"pp	`foo a(b) 1 
co	// c

pp	`foo x \\

pp	y + 1;

pp	`timescale
--	 
dv	1
--	ns
op	/
dv	1
--	ps

--	  
pp	`bar
--	 
dv	2

kw	import
--	 pkg::*; wire x;

kw	import
--	 "DPI-C" 
kw	pure
--	 
cf	function
--	 
dt	int
--	 
fu	g
op	();
--	 
dt	wire

--	import
st	"DPI-C"
--	 x

kw	export
--	 a
op	::
--	*
op	;
--	 
dt	wire
--	 y
op	;

cf	always
--	 
cf	begin :
dt	 (
--	 x 
cf	end

er	deassign
--	 x
op	;
--	 
er	defparam
--	 y
op	;
--	 
ot	randomize
op	(
ot	data
op	);
--	 
bn	#1
--	step 
dv	1
--	s int'
op	(
--	y
op	)
--	 
dv	3
--	'
op	(
--	x
op	)

--	x
at	 .b
--	 
at	..c
--	 
op	{
--	.a 
at	[.a
--	 
at	(.a
op	(
--	b
op	),
at	 .c
op	(
--	d
op	))
--	 a.
fu	b
op	(
--	c
op	)
--	 $.ab

kw	s
--	 
op	=
--	 
st	"a\\

st	b"
--	 
op	+
--	 
dv	1
op	;

cf	module
--	 m #
op	(
dt	parameter
--	 
dt	type
--	 T 
op	=
--	 
dt	logic
op	)
--	 
op	(
cf	interface
--	.mp bus
op	);
--	 
cf	endmodule
--	 
op	:
--	 m

"#,
    ),
];
