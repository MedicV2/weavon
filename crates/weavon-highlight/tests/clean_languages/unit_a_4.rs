use super::Case;

pub(super) const CASES: &[Case] = &[
    (
        r#"lua/w10-probe"#,
        r#"lua"#,
        false,
        r#"-- line comment TODO
--[[ block
comment ]]
--[==[ level comment ]==]
local M = {}
local function add(a, b) return a + b end
function M.new(...)
  local self = setmetatable({}, { __index = M })
  local s = "esc \n \"q\" \x41 \65" .. 'single' .. [[long
string]] .. [==[lvl]==]
  local n = 0x1F + 1.5e3 + 0xA.8p1 + 10 // 3 + 2 ^ 2 % 1
  if n ~= nil and not false or true then
    for i = 1, #s do print(i) end
  elseif type(n) == "number" then
    while true do break end
  else
    repeat goto done until n >= 1
  end
  ::done::
  return self, string.format("%d", n), table.insert, io.write, math.floor(1), os.time()
end
local t <const> = { x = 1, ["k"] = 2; 3 }
return M"#,
        r#"co	-- line comment 
al	TODO

co	--[[ block

co	comment ]]

co	--[==[ level comment ]==]

kw	local
--	 
cn	M
--	 
op	=
--	 
op	{}

kw	local
--	 
kw	function
--	 add
op	(
va	a
op	,
--	 
va	b
op	)
--	 
cf	return
--	 
va	a
--	 
op	+
--	 
va	b
--	 
kw	end

kw	function
--	 
cn	M
op	.
--	new
op	(...)

--	  
kw	local
--	 
va	self
--	 
op	=
--	 
fu	setmetatable
op	({},
--	 
op	{
--	 
bu	__index
--	 
op	=
--	 
cn	M
--	 
op	})

--	  
kw	local
--	 
va	s
--	 
op	=
--	 
st	"esc 
sc	\\n
st	 
sc	\\"
st	q
sc	\\"
st	 
sc	\\x41
st	 
sc	\\65
st	"
--	 
op	..
--	 
st	'single'
--	 
op	..
--	 
vs	[[long

vs	string]]
--	 
op	..
--	 
vs	[==[lvl]==]

--	  
kw	local
--	 
va	n
--	 
op	=
--	 
dv	0x1F
--	 
op	+
--	 
dv	1.5e3
--	 
op	+
--	 
dv	0xA.8p1
--	 
op	+
--	 
dv	10
--	 
op	//
--	 
dv	3
--	 
op	+
--	 
dv	2
--	 
op	^
--	 
dv	2
--	 
op	%
--	 
dv	1

--	  
cf	if
--	 
va	n
--	 
op	~=
--	 
kw	nil
--	 
kw	and
--	 
kw	not
--	 
kw	false
--	 
kw	or
--	 
kw	true
--	 
cf	then

--	    
cf	for
--	 
va	i
--	 
op	=
--	 
dv	1
op	,
--	 
op	#
va	s
--	 
cf	do
--	 
fu	print
op	(
va	i
op	)
--	 
cf	end

--	  
cf	elseif
--	 
fu	type
op	(
va	n
op	)
--	 
op	==
--	 
st	"number"
--	 
cf	then

--	    
cf	while
--	 
kw	true
--	 
cf	do
--	 
cf	break
--	 
cf	end

--	  
cf	else

--	    
cf	repeat
--	 
cf	goto
--	 
va	done
--	 
cf	until
--	 
va	n
--	 
op	>=
--	 
dv	1

--	  
cf	end

--	  
op	::
va	done
op	::

--	  
cf	return
--	 
va	self
op	,
--	 
fu	string.format
op	(
st	"%d"
op	,
--	 
va	n
op	),
--	 
fu	table.insert
op	,
--	 
fu	io.write
op	,
--	 
fu	math.floor
op	(
dv	1
op	),
--	 
fu	os.time
op	()

kw	end

kw	local
--	 
va	t
--	 
at	<const>
--	 
op	=
--	 
op	{
--	 
va	x
--	 
op	=
--	 
dv	1
op	,
--	 
op	[
st	"k"
op	]
--	 
op	=
--	 
dv	2
op	;
--	 
dv	3
--	 
op	}

cf	return
--	 
cn	M

"#,
    ),
    (
        r#"perl/w10-probe"#,
        r#"perl"#,
        false,
        r#"#!/usr/bin/perl
# line comment TODO
use strict;
use warnings;
use List::Util qw(sum max);
package Foo::Bar;
our $VERSION = '1.0';
my ($x, @arr, %h) = (1, (1, 2), (a => 1));
my $s = "interp $x @arr $h{a} ${x} \n\t";
my $t = 'single \' q';
my $n = 0x1F + 0b101 + 017 + 1_000 + 1.5e3;
if ($s =~ m/^a(b+)c$/i && $t !~ /x/) { print "match $1\n"; }
$s =~ s/foo/bar/g;
$s =~ tr/a-z/A-Z/;
my @w = qw(a b c);
my $q = qq{braced $x}; my $r = q(paren);
my $re = qr/\d+\s*/x;
sub greet { my ($name) = @_; return "Hi $name"; }
foreach my $i (0..$#arr) { next if $i; last; }
unless (defined $x) { die "no"; } else { warn 'w'; }
open(my $fh, '<', $file) or die "cannot: $!";
print STDERR <<"EOT";
heredoc $x
EOT
print <<'RAW';
raw $x
RAW
local $_ = shift; $x->{key}[0]->method(@ARGV);
__END__
trailing pod"#,
        r#"kw	#!/usr/bin/perl

co	# line comment 
al	TODO

im	use
co	 
kw	strict
--	;

im	use
co	 
kw	warnings
--	;

im	use
co	 
--	List::Util 
ot	qw(
--	sum max
ot	)
--	;

kw	package
--	 
fu	Foo::Bar
--	;

kw	our
--	 
dt	$VERSION
--	 
op	=
--	 
ot	'
ss	1.0
ot	'
--	;

kw	my
--	 (
dt	$x
--	, 
dt	@arr
--	, 
dt	%h
--	) 
op	=
--	 (
dv	1
--	, (
dv	1
--	, 
dv	2
--	), (a 
op	=>
--	 
dv	1
--	));

kw	my
--	 
dt	$s
--	 
op	=
--	 
ot	"
st	interp 
dt	$x
st	 
dt	@arr
st	 
dt	$h
st	{a} 
dt	${x}
st	 
ch	\\n\\t
ot	"
--	;

kw	my
--	 
dt	$t
--	 
op	=
--	 
ot	'
ss	single 
ch	\\'
ss	 q
ot	'
--	;

kw	my
--	 
dt	$n
--	 
op	=
--	 
bn	0x1F
--	 
op	+
--	 
bn	0b101
--	 
op	+
--	 
bn	017
--	 
op	+
--	 
dv	1_000
--	 
op	+
--	 
fl	1.5e3
--	;

cf	if
--	 (
dt	$s
--	 
op	=~
--	 
ot	m/
ch	^
ot	a
ch	(
ot	b
ch	+)
ot	c
ch	$
ot	/i
--	 
op	&&
--	 
dt	$t
--	 
op	!~
--	 
ot	/x/
--	) { 
fu	print
--	 
ot	"
st	match 
wa	$1
ch	\\n
ot	"
--	; }

dt	$s
--	 
op	=~
--	 
ot	s/foo/
st	bar
ot	/g
--	;

dt	$s
--	 
op	=~
--	 
ot	tr/a-z/A-Z/
--	;

kw	my
--	 
dt	@w
--	 
op	=
--	 
ot	qw(
--	a b c
ot	)
--	;

kw	my
--	 
dt	$q
--	 
op	=
--	 
ot	qq{
st	braced 
dt	$x
ot	}
--	; 
kw	my
--	 
dt	$r
--	 
op	=
--	 
ot	q(
ss	paren
ot	)
--	;

kw	my
--	 
dt	$re
--	 
op	=
--	 
ot	qr/
bn	\\d
ch	+
bn	\\s
ch	*
ot	/x
--	;

kw	sub 
fu	greet
--	 { 
kw	my
--	 (
dt	$name
--	) 
op	=
--	 
dt	@_
--	; 
cf	return
--	 
ot	"
st	Hi 
dt	$name
ot	"
--	; }

cf	foreach
--	 
kw	my
--	 
dt	$i
--	 (
fl	0.
--	.
dt	$#arr
--	) { 
cf	next
--	 
cf	if
--	 
dt	$i
--	; 
cf	last
--	; }

cf	unless
--	 (
fu	defined
--	 
dt	$x
--	) { 
fu	die
--	 
ot	"
st	no
ot	"
--	; } 
cf	else
--	 { 
fu	warn
--	 
ot	'
ss	w
ot	'
--	; }

fu	open
--	(
kw	my
--	 
dt	$fh
--	, 
ot	'
ss	<
ot	'
--	, 
dt	$file
--	) 
ot	or
--	 
fu	die
--	 
ot	"
st	cannot: 
wa	$!
ot	"
--	;

fu	print
--	 STDERR 
ot	<<
kw	"EOT";

st	heredoc 
dt	$x

kw	EOT

fu	print
--	 
ot	<<
kw	'RAW';

ss	raw $x

kw	RAW

kw	local
--	 
wa	$_
--	 
op	=
--	 
fu	shift
--	; 
dt	$x
--	->{key}[
dv	0
--	]
op	->
--	method(
wa	@ARGV
--	);

kw	__END__

co	trailing pod

"#,
    ),
    (
        r#"cs/w10-probe"#,
        r#"cs"#,
        false,
        r#"// line comment TODO
/* block */
/// <summary>Doc comment</summary>
#region Setup
#if DEBUG
using System;
using System.Collections.Generic;
#endif
namespace App.Core;
[Serializable, Obsolete("x")]
public sealed class Foo<T> : Base, IDisposable where T : class
{
    private readonly int _n = 0x1F + 0b1010 + 1_000 + 10L + 2.5f + 3.0m + 1e3d;
    public string Name { get; init; } = @"verbatim ""q"" \n";
    public event EventHandler? Changed;
    public async Task<int> RunAsync(object o, ref int r, out bool b)
    {
        var s = $"interp {Name} {_n:X} \t";
        var raw = """
            raw "string"
            """;
        char c = 'c'; char e = '\n';
        if (o is null) throw new ArgumentNullException(nameof(o));
        foreach (var x in new List<int> { 1, 2 }) { yield return x; }
        switch (r) { case 1: break; default: goto end; }
        b = true && !false;
        lock (this) { checked { r++; } }
        using var d = new MemoryStream();
        end: return await Task.FromResult(sizeof(int) + typeof(T).Name.Length);
    }
    record Person(string First, int Age);
    dynamic dyn = null; decimal m; ulong u; nint ni;
}
#endregion"#,
        r#"co	// line comment 
al	TODO

co	/* block */

co	/// 
kw	<summary>
co	Doc comment
kw	</summary>

dv	#region Setup

kw	#if
--	 DEBUG

kw	using
--	 System
op	;

kw	using
--	 System
op	.
fu	Collections
op	.
fu	Generic
op	;

kw	#endif

kw	namespace
--	 App
op	.
fu	Core
op	;

op	[
--	Serializable
op	,
--	 
fu	Obsolete
op	(
st	"x"
op	)]

kw	public
--	 
kw	sealed
--	 
kw	class
--	 Foo
op	<
--	T
op	>
--	 
op	:
--	 Base
op	,
--	 IDisposable where T 
op	:
--	 
kw	class

op	{

--	    
kw	private
--	 
kw	readonly
--	 
dt	int
--	 _n 
op	=
--	 
bn	0x1F
--	 
op	+
--	 
dv	0
--	b1010 
op	+
--	 
dv	1
--	_000 
op	+
--	 
dv	10L
--	 
op	+
--	 
fl	2.5f
--	 
op	+
--	 
fl	3.0m
--	 
op	+
--	 
dv	1
--	e3d
op	;

--	    
kw	public
--	 
dt	string
--	 Name 
op	{
--	 
kw	get
op	;
--	 init
op	;
--	 
op	}
--	 
op	=
--	 @
st	"verbatim ""q"" 
sc	\\n
st	"
op	;

--	    
kw	public
--	 
kw	event
--	 EventHandler
op	?
--	 Changed
op	;

--	    
kw	public
--	 async Task
op	<
dt	int
op	>
--	 
fu	RunAsync
op	(
dt	object
--	 o
op	,
--	 
kw	ref
--	 
dt	int
--	 r
op	,
--	 
kw	out
--	 
dt	bool
--	 b
op	)

--	    
op	{

--	        
dt	var
--	 s 
op	=
--	 $
st	"interp {Name} {_n:X} 
sc	\\t
st	"
op	;

--	        
dt	var
--	 raw 
op	=
--	 
st	"""

--	            raw 
st	"string"

--	            
st	""";

--	        
dt	char
--	 c 
op	=
--	 
ch	'c'
op	;
--	 
dt	char
--	 e 
op	=
--	 
ch	'\\n'
op	;

--	        
kw	if
--	 
op	(
--	o 
kw	is
--	 
kw	null
op	)
--	 
kw	throw
--	 
kw	new
--	 
fu	ArgumentNullException
op	(
fu	nameof
op	(
--	o
op	));

--	        
kw	foreach
--	 
op	(
dt	var
--	 x 
kw	in
--	 
kw	new
--	 List
op	<
dt	int
op	>
--	 
op	{
--	 
dv	1
op	,
--	 
dv	2
--	 
op	})
--	 
op	{
--	 
kw	yield
--	 
kw	return
--	 x
op	;
--	 
op	}

--	        
kw	switch
--	 
op	(
--	r
op	)
--	 
op	{
--	 
kw	case
--	 
dv	1
op	:
--	 
kw	break
op	;
--	 
kw	default
op	:
--	 
kw	goto
--	 end
op	;
--	 
op	}

--	        b 
op	=
--	 
kw	true
--	 
op	&&
--	 
op	!
kw	false
op	;

--	        
kw	lock
--	 
op	(
kw	this
op	)
--	 
op	{
--	 
kw	checked
--	 
op	{
--	 r
op	++;
--	 
op	}
--	 
op	}

--	        
kw	using
--	 
dt	var
--	 d 
op	=
--	 
kw	new
--	 
fu	MemoryStream
op	();

--	        end
op	:
--	 
kw	return
--	 await Task
op	.
fu	FromResult
op	(
kw	sizeof
op	(
dt	int
op	)
--	 
op	+
--	 
kw	typeof
op	(
--	T
op	).
fu	Name
op	.
fu	Length
op	);

--	    
op	}

--	    record 
fu	Person
op	(
dt	string
--	 First
op	,
--	 
dt	int
--	 Age
op	);

--	    dynamic dyn 
op	=
--	 
kw	null
op	;
--	 
dt	decimal
--	 m
op	;
--	 
dt	ulong
--	 u
op	;
--	 nint ni
op	;

op	}

dv	#endregion

"#,
    ),
    (
        r#"php/w10-probe"#,
        r#"php"#,
        false,
        r#"<!DOCTYPE html>
<p class="x">Hello <?= $name ?></p>
<?php
// line comment TODO
# hash comment
/* block */
/** @param int $x Doc */
declare(strict_types=1);
namespace App\Models;
use Foo\Bar as Baz;
#[Attribute]
final class User extends Model implements JsonSerializable {
    public const MAX = 0x1F + 0b11 + 017 + 1_000 + 1.5e3;
    private ?string $name = null;
    public function __construct(private readonly int $id = 0) {}
    public static function find(array $ids, callable $cb): static|false {
        $s = "interp $name {$this->id} ${x} \n";
        $t = 'single \' q';
        $h = <<<EOT
heredoc $name
EOT;
        $n = <<<'NOW'
nowdoc
NOW;
        if (isset($ids[0]) && !empty($ids)) { return new static(); }
        foreach ($ids as $k => $v) { echo $v; continue; }
        match(true) { default => throw new \Exception("e") };
        $fn = fn($x) => $x * 2;
        return array_map($cb, $ids) ?? TRUE;
    }
}
?>
<div>after</div>"#,
        r#"op	<!
cn	DOCTYPE
--	 html
op	>

op	<
--	p 
kw	class
op	=
st	"x"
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

co	// line comment 
al	TODO

co	# hash comment

co	/* block */

co	/** 
an	@param
co	 
cv	int
co	 $x Doc */

kw	declare
--	(strict_types
op	=
dv	1
--	)
ot	;

kw	namespace
--	 App\\Models
ot	;

kw	use
--	 Foo\\Bar 
kw	as
--	 Baz
ot	;

at	#[
--	Attribute
at	]

kw	final
--	 
kw	class
--	 User 
kw	extends
--	 Model 
kw	implements
--	 
bu	JsonSerializable
--	 {

--	    
kw	public
--	 
kw	const
--	 
fu	MAX
--	 
op	=
--	 
bn	0x1F
--	 
op	+
--	 
bn	0b11
--	 
op	+
--	 
bn	017
--	 
op	+
--	 
dv	1_000
--	 
op	+
--	 
fl	1.5e3
ot	;

--	    
kw	private
--	 
ot	?
dt	string
--	 
va	$name
--	 
op	=
--	 
kw	null
ot	;

--	    
kw	public
--	 
kw	function
--	 
bu	__construct
--	(
kw	private
--	 
dt	readonly
--	 
dt	int
--	 
va	$id
--	 
op	=
--	 
dv	0
--	) {}

--	    
kw	public
--	 
kw	static
--	 
kw	function
--	 find(
dt	array
--	 
va	$ids
ot	,
--	 
kw	callable
--	 
va	$cb
--	)
ot	:
--	 
kw	static
op	|
kw	false
--	 {

--	        
va	$s
--	 
op	=
--	 
st	"interp 
va	$name
st	 
--	{
va	$this
--	->id}
st	 
va	$
--	{
va	x
--	}
st	 
sc	\\n
st	"
ot	;

--	        
va	$t
--	 
op	=
--	 
st	'single 
sc	\\'
st	 q'
ot	;

--	        
va	$h
--	 
op	=
--	 
ss	<<<EOT

st	heredoc 
va	$name

ss	EOT
--	;

--	        
va	$n
--	 
op	=
--	 
vs	<<<'NOW'

st	nowdoc

vs	NOW
--	;

--	        
cf	if
--	 (
kw	isset
--	(
va	$ids
--	[
dv	0
--	]) 
op	&&
--	 
op	!
kw	empty
--	(
va	$ids
--	)) { 
cf	return
--	 
kw	new
--	 
kw	static
--	()
ot	;
--	 }

--	        
cf	foreach
--	 (
va	$ids
--	 
kw	as
--	 
va	$k
--	 => 
va	$v
--	) { 
kw	echo
--	 
va	$v
ot	;
--	 
cf	continue
ot	;
--	 }

--	        
cf	match
--	(
kw	true
--	) { 
cf	default
--	 => 
cf	throw
--	 
kw	new
--	 \\
bu	Exception
--	(
st	"e"
--	) }
ot	;

--	        
va	$fn
--	 
op	=
--	 
kw	fn
--	(
va	$x
--	) => 
va	$x
--	 
op	*
--	 
dv	2
ot	;

--	        
cf	return
--	 
fu	array_map
--	(
va	$cb
ot	,
--	 
va	$ids
--	) 
op	??
--	 
kw	TRUE
ot	;

--	    }

--	}

kw	?>

op	<
--	div
op	>
--	after
op	</
--	div
op	>

"#,
    ),
    (
        r#"sql/w10-probe"#,
        r#"sql"#,
        false,
        r#"-- line comment TODO
/* block
   comment */
SELECT a.id, COUNT(*) AS n, MAX(b.x), 'it''s', "Quoted Id", `bt`
FROM users a LEFT OUTER JOIN orders b ON a.id = b.uid
WHERE a.age >= 18 AND b.total <> 0 OR NOT a.flag IS NULL
GROUP BY a.id HAVING n > 1 ORDER BY n DESC LIMIT 10;
INSERT INTO t (c1, c2) VALUES (1, 2.5e3), (0x1F, -3);
UPDATE t SET c = TRUE WHERE id IN (1, 2) ;
CREATE TABLE IF NOT EXISTS t (id INTEGER PRIMARY KEY, name VARCHAR(20) NOT NULL, d DATE, ts TIMESTAMP DEFAULT CURRENT_TIMESTAMP);
select lower(name), coalesce(x, 0), cast(y as numeric) from t where x between 1 and 2;
BEGIN TRANSACTION; COMMIT; ROLLBACK;
DROP INDEX idx; # hash comment
CASE WHEN x = 1 THEN 'a' ELSE 'b' END
x || y, @var, :param, ?"#,
        r#"co	-- line comment 
al	TODO

co	/* block

co	   comment */

kw	SELECT
--	 a.
kw	id
--	, 
fu	COUNT
--	(
op	*
--	) 
kw	AS
--	 n, 
fu	MAX
--	(b.x), 
st	'it
ch	''
st	s'
--	, 
ot	"Quoted Id"
--	, `bt`

kw	FROM
--	 users a 
kw	LEFT
--	 
kw	OUTER
--	 
kw	JOIN
--	 orders b 
kw	ON
--	 a.
kw	id
--	 
op	=
--	 b.
fu	uid

kw	WHERE
--	 a.age 
op	>=
--	 
dv	18
--	 
kw	AND
--	 b.total 
op	<>
--	 
dv	0
--	 
kw	OR
--	 
kw	NOT
--	 a.flag 
kw	IS
--	 
kw	NULL

kw	GROUP
--	 
kw	BY
--	 a.
kw	id
--	 
kw	HAVING
--	 n 
op	>
--	 
dv	1
--	 
kw	ORDER
--	 
kw	BY
--	 n 
kw	DESC
--	 
kw	LIMIT
--	 
dv	10
--	;

kw	INSERT
--	 
kw	INTO
--	 t (c1, c2) 
kw	VALUES
--	 (
dv	1
--	, 
fl	2.5e3
--	), (
bn	0x1F
--	, 
op	-
dv	3
--	);

kw	UPDATE
--	 t 
kw	SET
--	 c 
op	=
--	 
kw	TRUE
--	 
kw	WHERE
--	 
kw	id
--	 
kw	IN
--	 (
dv	1
--	, 
dv	2
--	) ;

kw	CREATE
--	 
kw	TABLE
--	 
cf	IF
--	 
kw	NOT
--	 
kw	EXISTS
--	 t (
kw	id
--	 
dt	INTEGER
--	 
kw	PRIMARY
--	 
kw	KEY
--	, name 
dt	VARCHAR
--	(
dv	20
--	) 
kw	NOT
--	 
kw	NULL
--	, d 
dt	DATE
--	, ts 
dt	TIMESTAMP
--	 
kw	DEFAULT
--	 
fu	CURRENT_TIMESTAMP
--	);

kw	select
--	 
fu	lower
--	(name), 
fu	coalesce
--	(x, 
dv	0
--	), 
fu	cast
--	(y 
kw	as
--	 
dt	numeric
--	) 
kw	from
--	 t 
kw	where
--	 x 
kw	between
--	 
dv	1
--	 
kw	and
--	 
dv	2
--	;

cf	BEGIN
--	 
kw	TRANSACTION
--	; 
kw	COMMIT
--	; 
kw	ROLLBACK
--	;

kw	DROP
--	 
kw	INDEX
--	 idx; # 
kw	hash
--	 
kw	comment

cf	CASE
--	 
cf	WHEN
--	 x 
op	=
--	 
dv	1
--	 
cf	THEN
--	 
st	'a'
--	 
cf	ELSE
--	 
st	'b'
--	 
cf	END

--	x 
op	||
--	 y, @var, 
ch	:param
--	, ?

"#,
    ),
    (
        r#"sqlmysql/w10-probe"#,
        r#"sqlmysql"#,
        false,
        r#"-- c
# hash comment
/* b */
SELECT `col`, "dq", 'sq\'s', @v, @@global.x FROM t WHERE a <=> b AND x REGEXP '^a';
CREATE TABLE t (id INT UNSIGNED AUTO_INCREMENT, j JSON, e ENUM('a','b')) ENGINE=InnoDB;
DELIMITER //
select now(), concat('a', 'b'), 0x1F, b'101', 1.5e3, NULL, TRUE;"#,
        r#"co	-- c

co	# hash comment

co	/* b */

kw	SELECT
--	 
st	`col`
--	, 
st	"dq"
--	, 
st	'sq
ch	\\'
st	s'
--	, @v, @@global
ch	.
--	x 
kw	FROM
--	 t 
kw	WHERE
--	 a 
op	<=>
--	 b 
kw	AND
--	 x 
kw	REGEXP
--	 
st	'^a'
--	;

kw	CREATE
--	 
kw	TABLE
--	 t (id 
dt	INT
--	 
kw	UNSIGNED
--	 
kw	AUTO_INCREMENT
--	, j JSON, e 
dt	ENUM
--	(
st	'a'
--	,
st	'b'
--	)) ENGINE
op	=
kw	InnoDB
--	;

--	DELIMITER 
op	//

kw	select
--	 
fu	now
--	(), 
fu	concat
--	(
st	'a'
--	, 
st	'b'
--	), 
bn	0x1F
--	, b
st	'101'
--	, 
fl	1.5e3
--	, 
kw	NULL
--	, TRUE;

"#,
    ),
    (
        r#"sqlpostgresql/w10-probe"#,
        r#"sqlpostgresql"#,
        false,
        r#"-- c
/* b */
SELECT $1, 'str', E'esc\n', $$dollar
body$$, $tag$x$tag$, x::int, ARRAY[1,2], 'a' || 'b' FROM t WHERE j @> '{}' AND name ILIKE 'a%';
CREATE OR REPLACE FUNCTION f(a integer) RETURNS SETOF text LANGUAGE plpgsql AS $$ BEGIN RETURN; END $$;
select now(), coalesce(a, 0), 1.5e3, NULL, true from t;"#,
        r#"co	-- c

co	/* b */

kw	SELECT
--	 
op	$1, 'str', E'esc\\n', $
vs	$dollar

vs	body$$, $tag$x$tag$, x::int, ARRAY[1,2], 'a' || 'b' FROM t WHERE j @> '{}' AND name ILIKE 'a%';

vs	CREATE OR REPLACE FUNCTION f(a integer) RETURNS SETOF text LANGUAGE plpgsql AS $$ BEGIN RETURN; END $$;

vs	select now(), coalesce(a, 0), 1.5e3, NULL, true from t;

"#,
    ),
    (
        r#"sqlpostgresql/w10-probe-2"#,
        r#"sqlpostgresql"#,
        false,
        r#"SELECT 'str', E'esc\n', x::int, ARRAY[1,2], 'a' || 'b' FROM t WHERE j @> '{}' AND name ILIKE 'a%';
select now(), coalesce(a, 0), 1.5e3, NULL, true, "QuotedId", $1 from t; -- c
CREATE FUNCTION f() RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql;
DO $body$ BEGIN RAISE NOTICE 'x'; END $body$;"#,
        r#"kw	SELECT
--	 
vs	'str
st	'
--	, 
st	E'esc
ch	\\n
st	'
--	, x
ch	::
dt	int
--	, 
kw	ARRAY
--	[
dv	1
--	,
dv	2
--	], 
vs	'a
st	'
--	 
op	||
--	 
vs	'b
st	'
--	 
kw	FROM
--	 
kw	t
--	 
kw	WHERE
--	 j 
op	@>
--	 
vs	'{}
st	'
--	 
kw	AND
--	 
kw	name
--	 
kw	ILIKE
--	 
vs	'a%
st	'
--	;

kw	select
--	 
fu	now
--	(), 
fu	coalesce
--	(
kw	a
--	, 
dv	0
--	), 
fl	1.5e3
--	, 
kw	NULL
--	, 
kw	true
--	, 
ot	"QuotedId"
--	, $1 
kw	from
--	 
kw	t
--	; 
co	-- c

kw	CREATE FUNCTION
--	 f() 
kw	RETURNS
--	 
dt	int
--	 
kw	AS
--	 
fu	$$
--	 
kw	SELECT
--	 
dv	1
--	 
fu	$$
--	 
kw	LANGUAGE
--	 
kw	sql
--	;

kw	DO $body$
--	 
cf	BEGIN
--	 RAISE NOTICE 
vs	'x
st	'
--	; 
cf	END
--	 
fu	$body$
--	;

"#,
    ),
];
