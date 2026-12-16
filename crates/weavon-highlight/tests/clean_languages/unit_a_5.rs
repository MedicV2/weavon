use super::Case;

pub(super) const CASES: &[Case] = &[
    (
        r#"cobol/w10-dep116"#,
        r#"cobol"#,
        false,
        r#"           EXEC SQL
               SELECT NAME INTO :WS-NAME FROM USERS WHERE ID = 42
           END-EXEC."#,
        r#"--	           
re	EXEC SQL

--	               
kw	SELECT
--	 NAME 
kw	INTO
--	 
ch	:WS
op	-
--	NAME 
kw	FROM
--	 USERS 
kw	WHERE
--	 
kw	ID
--	 
op	=
--	 
dv	42

--	           
re	END-EXEC
--	.

"#,
    ),
    (
        r#"sas/w10-dep1087"#,
        r#"sas"#,
        false,
        r#"proc sql;
  create table big as
  select name, age from sashelp.class
  where age > 13 order by age;
quit;"#,
        r#"kw	proc sql
--	;

--	  
kw	create
--	 
kw	table
--	 big 
kw	as

--	  
kw	select
--	 name, age 
kw	from
--	 sashelp.
kw	class

--	  
kw	where
--	 age 
op	>
--	 
dv	13
--	 
kw	order
--	 
kw	by
--	 age;

kw	quit;

"#,
    ),
    (
        r#"sas/w10-dep1089"#,
        r#"sas"#,
        false,
        r#"proc lua;
submit;
local x = 10
print("lua " .. x)
endsubmit;
run;"#,
        r#"kw	proc lua
--	;

kw	submit;

kw	local
--	 
va	x
--	 
op	=
--	 
dv	10

fu	print
op	(
st	"lua "
--	 
op	..
--	 
va	x
op	)

kw	endsubmit;

kw	run;

"#,
    ),
    (
        r#"raku/w10-dep1032"#,
        r#"raku"#,
        false,
        r#"my token word { \w+ }
my regex pair { <word> '=' <word> }
say "a=b" ~~ /<pair>/;
say m:P5/^\w+$/;"#,
        r#"kw	my
--	 
kw	token
--	 word {
ot	 
bn	\\w
cf	+
ot	 
--	}

kw	my
--	 
kw	regex
--	 pair {
ot	 
ch	<
bn	word
ch	>
ot	 
ch	'
st	=
ch	'
ot	 
ch	<
bn	word
ch	>
ot	 
--	}

fu	say
--	 
ch	"
st	a=b
ch	"
--	 
op	~~
--	 
vs	/
ch	<
bn	pair
ch	>
vs	/
--	;

fu	say
--	 
vs	m
kw	:P5
ot	/
ch	^
bn	\\w
ch	+$
ot	/
--	;

"#,
    ),
    (
        r#"orgmode/w10-dep911"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC rust
fn main() { println!("x"); }
#+END_SRC
#+BEGIN_SRC go
func main() {}
#+END_SRC"#,
        r#"in	#+BEGIN_SRC rust

kw	fn
--	 main() 
op	{
--	 
pp	println!
--	(
st	"x"
--	)
op	;
--	 
op	}

in	#+END_SRC

in	#+BEGIN_SRC go

kw	func
--	 main
op	()
--	 
op	{}

in	#+END_SRC

"#,
    ),
    (
        r#"orgmode/w10-dep912"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC html
<p class="x">hi</p>
#+END_SRC
#+BEGIN_SRC css
p { color: red; }
#+END_SRC"#,
        r#"in	#+BEGIN_SRC h
--	tml

op	<
--	p class
op	=
st	"x"
op	>
--	hi
op	</
--	p
op	>

in	#+END_SRC

in	#+BEGIN_SRC cs
--	s

--	p 
op	{
--	 color
op	:
--	 red
op	;
--	 
op	}

in	#+END_SRC

"#,
    ),
    (
        r#"orgmode/w10-dep913"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC sql
SELECT * FROM t WHERE id = 1;
#+END_SRC
#+BEGIN_SRC nim
echo "nim"
#+END_SRC
#+BEGIN_SRC odin
x := 1
#+END_SRC"#,
        r#"in	#+BEGIN_SRC sql

kw	SELECT
--	 
op	*
--	 
kw	FROM
--	 t 
kw	WHERE
--	 id 
op	=
--	 
dv	1
--	;

in	#+END_SRC

in	#+BEGIN_SRC nim

cf	echo
--	 
st	"nim"

in	#+END_SRC

in	#+BEGIN_SRC odin

va	x 
op	:=
--	 
dv	1

in	#+END_SRC

"#,
    ),
    (
        r#"orgmode/w10-dep922"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC ruby
puts "r"
#+END_SRC
#+BEGIN_SRC java
class A {}
#+END_SRC
#+BEGIN_SRC php
<?php echo 1; ?>
#+END_SRC"#,
        r#"in	#+BEGIN_SRC ruby

fu	puts
--	 
st	"r"

in	#+END_SRC

in	#+BEGIN_SRC java

kw	class
--	 A 
op	{}

in	#+END_SRC

in	#+BEGIN_SRC php

op	<
ot	?
--	php 
kw	echo
--	 
dv	1
ot	;
--	 ?>

--	#+END_SRC

"#,
    ),
    (
        r#"cpp/w10-probe"#,
        r#"cpp"#,
        false,
        r#"// comment
#include <vector>
template <typename T> concept C = requires(T t) { t.f(); };
int main() { auto x = 1'000 + 0x1F + 1.5e3f + 10ull; std::vector<int> v{1}; co_return; constexpr bool b = true; nullptr; R"(raw)"; u8"s"; }"#,
        r#"co	// comment

pp	#include 
im	<vector>

kw	template
--	 
op	<
kw	typename
--	 T
op	>
--	 
kw	concept
--	 C 
op	=
--	 
kw	requires
op	(
--	T t
op	)
--	 
op	{
--	 t
op	.
--	f
op	();
--	 
op	};

dt	int
--	 main
op	()
--	 
op	{
--	 
kw	auto
--	 x 
op	=
--	 
dv	1'000
--	 
op	+
--	 
bn	0x1F
--	 
op	+
--	 
fl	1.5e3
bu	f
--	 
op	+
--	 
dv	10
bu	ull
op	;
--	 
bu	std::
--	vector
op	<
dt	int
op	>
--	 v
op	{
dv	1
op	};
--	 
cf	co_return
op	;
--	 
kw	constexpr
--	 
dt	bool
--	 b 
op	=
--	 
kw	true
op	;
--	 
kw	nullptr
op	;
--	 
st	R"(
vs	raw
st	)"
op	;
--	 
st	u8"s"
op	;
--	 
op	}

"#,
    ),
    (
        r#"isocpp/w10-probe"#,
        r#"isocpp"#,
        false,
        r#"// comment
#include <vector>
template <typename T> concept C = requires(T t) { t.f(); };
int main() { auto x = 1'000 + 0x1F + 1.5e3f + 10ull; std::vector<int> v{1}; co_return; constexpr bool b = true; nullptr; R"(raw)"; u8"s"; }"#,
        r#"co	// comment

pp	#include 
im	<vector>

kw	template
--	 
op	<
kw	typename
--	 T
op	>
--	 
kw	concept
--	 C 
op	=
--	 
kw	requires
op	(
--	T t
op	)
--	 
op	{
--	 t
op	.
--	f
op	();
--	 
op	};

dt	int
--	 main
op	()
--	 
op	{
--	 
kw	auto
--	 x 
op	=
--	 
dv	1'000
--	 
op	+
--	 
bn	0x1F
--	 
op	+
--	 
fl	1.5e3
bu	f
--	 
op	+
--	 
dv	10
bu	ull
op	;
--	 
bu	std::
--	vector
op	<
dt	int
op	>
--	 v
op	{
dv	1
op	};
--	 
cf	co_return
op	;
--	 
kw	constexpr
--	 
dt	bool
--	 b 
op	=
--	 
kw	true
op	;
--	 
kw	nullptr
op	;
--	 
st	R"(
vs	raw
st	)"
op	;
--	 
st	u8"s"
op	;
--	 
op	}

"#,
    ),
    (
        r#"w10-fix/yaml flow keys"#,
        r#"yaml"#,
        false,
        r#"{"a": 1}
{'a' : 1, "b\"c": ["d": 2]}
k: {"a": 1, 'b': 2}"#,
        r#"kw	{
fu	"a"
kw	:
fu	 
dv	1
kw	}

kw	{
fu	'a' 
kw	:
fu	 
dv	1
kw	,
at	 
fu	"b
sc	\\"
fu	c"
kw	:
fu	 
kw	[
fu	"d"
kw	:
fu	 
dv	2
kw	]}

fu	k
kw	:
at	 
kw	{
fu	"a"
kw	:
fu	 
dv	1
kw	,
at	 
fu	'b'
kw	:
fu	 
dv	2
kw	}

"#,
    ),
    (
        r#"w10-fix/orgmode yaml stack"#,
        r#"orgmode"#,
        false,
        r#"#+BEGIN_SRC yaml
key: value
list: [1, 2]
#+END_SRC
#+BEGIN_SRC json
{"a": [1, true, null]}
#+END_SRC"#,
        r#"in	#+BEGIN_SRC yaml

fu	key
kw	:
at	 value

fu	list
kw	:
at	 
kw	[
dv	1
kw	,
at	 
dv	2
kw	]

co	#+END_SRC

co	#+BEGIN_SRC json

kw	{
fu	"a"
kw	:
fu	 
kw	[
dv	1
kw	,
at	 
ch	true
kw	,
at	 
ch	null
kw	]}

in	#+END_SRC

"#,
    ),
    (
        r#"w10-fix/javascript tagged template"#,
        r#"javascript"#,
        false,
        r#"tag `x`; tag`y`; a.tag `z`; f (1); a.b`q`"#,
        r#"fu	tag
--	 
vs	`x`
op	;
--	 
fu	tag
vs	`y`
op	;
--	 a
op	.
fu	tag
--	 
vs	`z`
op	;
--	 
fu	f
--	 (
dv	1
--	)
op	;
--	 a
op	.
fu	b
vs	`q`

"#,
    ),
    (
        r#"w10-fix/javascriptreact jsx after colon"#,
        r#"javascriptreact"#,
        false,
        r#"const d = ok ? A : <B x="1" />;
const e = ok ? A /> : <B x="1" />;"#,
        r#"kw	const
--	 d 
op	=
--	 ok 
op	?
--	 A 
op	: 
fu	<B
--	 
ot	x
op	=
st	"1"
--	 
fu	/>
op	;

kw	const
--	 e 
op	=
--	 ok 
op	?
--	 A 
op	/>
--	 
op	: 
fu	<B
--	 
ot	x
op	=
st	"1"
--	 
fu	/>
op	;

"#,
    ),
    (
        r#"w10-fix/elixir at runs"#,
        r#"elixir"#,
        false,
        r#"x @1"z" @-x"z" @_a"z" @a?"z" @1-_"z" @1.2"z" @A.a"z""#,
        r#"--	x @1"z
st	" @-x"
--	z
st	" @_a"
--	z
st	" @a?"
--	z
st	" @1-_"
--	z
st	" @1.2"
--	z
st	" @A.a"
--	z
st	"

"#,
    ),
    (
        r#"w10-fix/elixireex at runs"#,
        r#"elixireex"#,
        false,
        r#"<%= @@@user %>
<%= a@user %>
<%= @user.name %>
<%= @1%> "z""#,
        r#"bu	<%=
--	 @@@user 
bu	%>

bu	<%=
--	 a
fu	@user
--	 
bu	%>

bu	<%=
--	 
fu	@user
--	.name 
bu	%>

bu	<%=
--	 @1%> 
st	"z"

"#,
    ),
    (
        r#"w10-fix/elixirheex values"#,
        r#"elixirheex"#,
        false,
        r#"<p>{@} a {@a}</p>
<p>{@@a} b</p>
<p classs="é>>Café 日本</p>
<div class="open
<div class="open
  more"#,
        r#"bu	<
kw	p
bu	>
st	{
--	@} a {
ot	@a
st	}
er	</
--	p
er	>

er	<
--	p
er	>
--	{@@a
st	}
--	 b
er	</
--	p
er	>

er	<
--	p classs
er	=
st	"é>>Café 日本</p>

st	<div class="
--	open

er	<
--	div class
er	=
st	"open

st	  more

"#,
    ),
    (
        r#"w10-fix/html values"#,
        r#"html"#,
        false,
        r#"<div class="a<b" id=c<d>
<p class='a</b' x=y</z>
<textarea>a<b &amp; c</textarea>"#,
        r#"dt	<
kw	div
ot	 class
op	=
st	"a
er	<
st	b"
ot	 id
op	=
st	c
er	<
st	d
dt	>

dt	<
kw	p
ot	 class
op	=
st	'a
er	<
st	/b'
ot	 x
op	=
st	y
er	<
st	/z
dt	>

dt	<
kw	textarea
dt	>
--	a<b 
dv	&amp;
--	 c
dt	</
kw	textarea
dt	>

"#,
    ),
    (
        r#"w10-fix/r unmatched"#,
        r#"r"#,
        false,
        r#"print(y))
{ }}
x[1]]"#,
        r#"fu	print
--	(y)
er	)

--	{ }
er	}

--	x[
dv	1
--	]]

"#,
    ),
    (
        r#"w10-fix/bash command words"#,
        r#"bash"#,
        false,
        r#""a", b
"a"x y
x"a", b
'a'b c
echo"a" b
"a";b c
for i in1 2 3; do echo; done
for i do x; done
int main(void) { return 0; }
echo a(b c)d e"#,
        r#"st	"a"
ex	,
--	 b

st	"a"
ex	x
--	 y

ex	x
st	"a"
ex	,
--	 b

st	'a'
ex	b
--	 c

ex	echo
st	"a"
--	 b

st	"a"
kw	;
ex	b
--	 c

cf	for
--	 i 
ex	in1
--	 2 3
kw	;
--	 
cf	do
--	 
bu	echo
kw	;
--	 
cf	done

cf	for
--	 i 
cf	do
--	 
ex	x
kw	;
--	 
cf	done

ex	int
--	 main
er	(
ex	void
kw	)
--	 
kw	{
--	 
cf	return
--	 
dv	0
kw	;
--	 
kw	}

bu	echo
--	 a
er	(
ex	b
--	 c
kw	)
ex	d
--	 e

"#,
    ),
    (
        r#"w10-fix/dockerfile cmd"#,
        r#"dockerfile"#,
        false,
        r#"CMD "python", "app.py"]
RUN for i in1 2 3; do \
      echo "$i"; \
    done"#,
        r#"kw	CMD
--	 
st	"python"
ex	,
--	 
st	"app.py"
--	]

kw	RUN
--	 
cf	for
--	 i 
ex	in1
--	 2 3
kw	;
--	 
cf	do
--	 
dt	\\

--	      
bu	echo
--	 
st	"
va	$i
st	"
kw	;
--	 
dt	\\

--	    
cf	done

"#,
    ),
    (
        r#"w10-fix/c directives"#,
        r#"c"#,
        false,
        r#"#+EN_SRC
#foo bar
#1 x
#
# x
#  define X 1
#IF x
#Pragma x
#include_next <a>"#,
        r#"pp	#
er	+EN_SRC

pp	#
er	foo bar

pp	#1 x

er	#

pp	# 
er	x

pp	#  define X 
dv	1

pp	#IF x

pp	#
er	Pragma x

pp	#include_next 
im	<a>

"#,
    ),
    (
        r#"w10-fix/cpp gcc and qt"#,
        r#"cpp"#,
        false,
        r#"struct __attribute__((aligned(8), unused)) S { __int128 x; };
if (__builtin_expect(x, 0)) __typeof__(x) y;
class W : public QObject { Q_OBJECT signals: void f(qint32); };
qDebug() << QString("a"); emit f(1);"#,
        r#"kw	struct
--	 
ex	__attribute__((aligned(8), unused))
--	 S 
op	{
--	 
dt	__int128
--	 x
op	;
--	 
op	};

cf	if
--	 
op	(
fu	__builtin_expect
op	(
--	x
op	,
--	 
dv	0
op	))
--	 
ex	__typeof__
op	(
--	x
op	)
--	 y
op	;

kw	class
--	 W 
op	:
--	 
kw	public
--	 
ex	QObject
--	 
op	{
--	 
ex	Q_OBJECT
--	 
ex	signals
op	:
--	 
dt	void
--	 f
op	(
ex	qint32
op	);
--	 
op	};

fu	qDebug
op	()
--	 
op	<<
--	 
ex	QString
op	(
st	"a"
op	);
--	 
ex	emit
--	 f
op	(
dv	1
op	);

"#,
    ),
    (
        r#"w10-fix/isocpp gcc"#,
        r#"isocpp"#,
        false,
        r#"struct __attribute__((packed)) S { __int128 x; };
class W : public QObject { Q_OBJECT };"#,
        r#"kw	struct
--	 
ex	__attribute__((packed))
--	 S 
op	{
--	 
dt	__int128
--	 x
op	;
--	 
op	};

kw	class
--	 W 
op	:
--	 
kw	public
--	 QObject 
op	{
--	 Q_OBJECT 
op	};

"#,
    ),
    (
        r#"w10-fix/gcc"#,
        r#"gcc"#,
        false,
        r#"struct __attribute__((packed)) S { __int128 x; }; int y = __builtin_foo(1) + __GNUC__;"#,
        r#"--	struct 
ex	__attribute__((packed))
--	 S { 
dt	__int128
--	 x; }; int y = 
fu	__builtin_foo
--	(1) + 
ot	__GNUC__
--	;

"#,
    ),
    (
        r#"perl/values-and-patterns"#,
        r#"perl"#,
        false,
        r#"use v5.36;
  no warnings 'once';
use Foo::Bar 1.2 qw(x) $y; # c
require Foo::Bar; use strict;
$a->b->c; $a->[0] / 2; $x++ + 1; $_->g; $1x; *main::foo = \&f;
x / 2 /; ( /d/ ); split /,/, $s; $j // $k; $a x= 2; @a / 2;
2 * 3; 2*3; 2 ** 3; x *; y; -e $f; -E $f; $a - --$b; %h->x;
"$a->b $c::d $_->e $+->f $+x %-5s @{a} @- $1x";
print <<~'T';
  t $x
  T
@*; $#*; $#{a};
__DATA__
data $x # c"#,
        r#"im	use
co	 
kw	v5.36
--	;

--	  
im	no
co	 
kw	warnings
--	 
ot	'
ss	once
ot	'
--	;

im	use
co	 
--	Foo::Bar 
fl	1.2
--	 
ot	qw(
--	x
ot	)
--	 
dt	$y
--	; 
co	# c

fu	require
--	 
fu	Foo::Bar
--	; 
fu	use
--	 
kw	strict
--	;

dt	$a
--	->
dt	b
--	->
dt	c
--	; 
dt	$a
--	->[
dv	0
--	] / 
dv	2
--	; 
dt	$x
--	++ 
op	+
--	 
dv	1
--	; 
wa	$_
--	->
dt	g
--	; 
wa	$1
dt	x
--	; 
dt	*main
--	::
dt	foo
--	 
op	=
--	 \\
op	&
--	f;

--	x / 
dv	2
--	 /; ( 
ot	/d/
--	 ); 
fu	split
--	 
ot	/,/
--	, 
dt	$s
--	; 
dt	$j
--	 // 
dt	$k
--	; 
dt	$a
--	 x= 
dv	2
--	; 
dt	@a
--	 / 
dv	2
--	;

dv	2
--	 
ot	*
--	 
dv	3
--	; 
dv	2
op	*
dv	3
--	; 
dv	2
--	 
op	*
ot	*
--	 
dv	3
--	; x 
wa	*;
--	 
ot	y; -e $f; -E $f;
--	 
dt	$a
--	 
op	-
--	 
op	--
dt	$b
--	; 
dt	%h
--	->
dt	x
--	;

ot	"
dt	$a
--	->
dt	b
st	 
dt	$c
--	::
dt	d
st	 
wa	$_
st	->e 
wa	$+
--	->
dt	f
st	 
wa	$+
st	x 
wa	%-
dt	5s
st	 
dt	@{a}
st	 
wa	@-
st	 
wa	$1
dt	x
ot	"
--	;

fu	print
--	 
op	<<~
ot	'
ss	T
ot	'
--	;

--	  t 
dt	$x

--	  T

dt	@
wa	*;
--	 
wa	$#*;
--	 
wa	$#
--	{a};

kw	__DATA__

--	data $x # c

"#,
    ),
    (
        r#"php/open-tags"#,
        r#"php"#,
        false,
        r#"<?= $a ?>
<p>Hello <?= $name ?></p>
<?php echo 1; ?><?PHP echo 2; ?>

<?php echo 3; ?> 
<?php echo 4; ?>x<?php echo 5; ?>
  <? echo 6; ?>
<?phpx"#,
        r#"kw	<?
op	=
--	 
va	$a
--	 
kw	?>

op	<
--	p
op	>
--	Hello 
op	<
ot	?
op	=
--	 
va	$name
--	 
kw	?>
op	</
--	p
op	>

op	<
ot	?
--	php 
kw	echo
--	 
dv	1
ot	;
--	 
kw	?><?PHP
--	 
kw	echo
--	 
dv	2
ot	;
--	 
kw	?>


kw	<?php
--	 
kw	echo
--	 
dv	3
ot	;
--	 
kw	?>
--	 

op	<
ot	?
--	php 
kw	echo
--	 
dv	4
ot	;
--	 
kw	?>
--	x
op	<
ot	?
--	php 
kw	echo
--	 
dv	5
ot	;
--	 
kw	?>

--	  
op	<
ot	?
--	 
kw	echo
--	 
dv	6
ot	;
--	 
kw	?>

kw	<?php
--	x

"#,
    ),
];
