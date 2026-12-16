use super::Case;

pub(super) const CASES: &[Case] = &[
    (
        r#"matlab/w10-probe"#,
        r#"matlab"#,
        false,
        r#"% comment TODO
%{
block comment
%}
function [out, n] = compute(x, varargin)
%COMPUTE help text
    if nargin < 2 && ~isempty(x)
        out = zeros(3, 3) + 1.5e3 + 0x1F + 2i;
    elseif x == 1
        out = 'single quoted';
    else
        out = "double quoted";
    end
    for k = 1:numel(x)
        A = x';  B = A.' * 2;  C = [1, 2; 3 4];
    end
    while true, break; end
    switch x
        case {1, 2}
            disp('one or two');
        otherwise
            error('bad: %d', x);
    end
    try, y = inv(A); catch err, rethrow(err); end
    s = struct('a', 1); c = {1, 'two'}; f = @(t) t.^2;
    fprintf('%s\n', mat2str(A)); n = pi + Inf + NaN + eps; ...
        continued = 1;
    !shell command
end"#,
        r#"co	% comment 
al	TODO

co	%{

va	block
--	 
va	comment

co	%}

kw	function
--	 [
va	out
op	,
--	 
va	n
--	] 
op	=
--	 
va	compute
--	(
va	x
op	,
--	 
va	varargin
--	)

co	%COMPUTE help text

--	    
kw	if
--	 
va	nargin
--	 
op	<
--	 
fl	2
--	 
op	&&
--	 
op	~
va	isempty
--	(
va	x
--	)

--	        
va	out
--	 
op	=
--	 
va	zeros
--	(
fl	3
op	,
--	 
fl	3
--	) 
op	+
--	 
fl	1.5e3
--	 
op	+
--	 
fl	0
va	x1F
--	 
op	+
--	 
fl	2i
op	;

--	    
kw	elseif
--	 
va	x
--	 
op	==
--	 
fl	1

--	        
va	out
--	 
op	=
--	 
ss	'single quoted'
op	;

--	    
kw	else

--	        
va	out
--	 
op	=
--	 
st	"double quoted"
op	;

--	    
kw	end

--	    
kw	for
--	 
va	k
--	 
op	=
--	 
fl	1
op	:
va	numel
--	(
va	x
--	)

--	        
va	A
--	 
op	=
--	 
va	x
op	';
--	  
va	B
--	 
op	=
--	 
va	A
op	.'
--	 
op	*
--	 
fl	2
op	;
--	  
va	C
--	 
op	=
--	 [
fl	1
op	,
--	 
fl	2
op	;
--	 
fl	3
--	 
fl	4
--	]
op	;

--	    
kw	end

--	    
kw	while
--	 
va	true
op	,
--	 
kw	break
op	;
--	 
kw	end

--	    
kw	switch
--	 
va	x

--	        
kw	case
--	 {
fl	1
op	,
--	 
fl	2
--	}

--	            
va	disp
--	(
ss	'one or two'
--	)
op	;

--	        
kw	otherwise

--	            
va	error
--	(
ss	'bad: %d'
op	,
--	 
va	x
--	)
op	;

--	    
kw	end

--	    
kw	try
op	,
--	 
va	y
--	 
op	=
--	 
va	inv
--	(
va	A
--	)
op	;
--	 
kw	catch
--	 
va	err
op	,
--	 
va	rethrow
--	(
va	err
--	)
op	;
--	 
kw	end

--	    
va	s
--	 
op	=
--	 
va	struct
--	(
ss	'a'
op	,
--	 
fl	1
--	)
op	;
--	 
va	c
--	 
op	=
--	 {
fl	1
op	,
--	 
ss	'two'
--	}
op	;
--	 
va	f
--	 
op	=
--	 
op	@
--	(
va	t
--	) 
va	t
op	.^
fl	2
op	;

--	    
va	fprintf
--	(
ss	'%s\\n'
op	,
--	 
va	mat2str
--	(
va	A
--	))
op	;
--	 
va	n
--	 
op	=
--	 
va	pi
--	 
op	+
--	 
va	Inf
--	 
op	+
--	 
va	NaN
--	 
op	+
--	 
va	eps
op	;
--	 
op	...

--	        
va	continued
--	 
op	=
--	 
fl	1
op	;

--	    
bn	!shell command

kw	end

"#,
    ),
    (
        r#"octave/w10-probe"#,
        r#"octave"#,
        false,
        r#"# hash comment TODO
% percent comment
function y = f(x)
  y = x .^ 2 + 1.5e3;  printf("%d\n", y);
  if x != 1 && !true, disp('a'); endif
  for i = 1:3, x += 1; endfor
  unwind_protect, error("e"); unwind_protect_cleanup, end_unwind_protect
endfunction"#,
        r#"co	# hash comment 
al	TODO

co	% percent comment

cf	function
--	 y 
op	=
--	 f(x)

--	  y 
op	=
--	 x 
op	.^
--	 
fl	2
--	 
op	+
--	 
fl	1.5e3
op	;
--	  
fu	printf
--	(
st	"%d\\n"
op	,
--	 y)
op	;

--	  
cf	if
--	 x 
op	!=
--	 
fl	1
--	 
op	&&
--	 
op	!
fu	true
op	,
--	 
fu	disp
--	(
st	'a'
--	)
op	;
--	 
cf	endif

--	  
cf	for
--	 
fu	i
--	 
op	=
--	 
fl	1
op	:
fl	3
op	,
--	 x 
op	+=
--	 
fl	1
op	;
--	 
cf	endfor

--	  
cf	unwind_protect
op	,
--	 
fu	error
--	(
st	"e"
--	)
op	;
--	 
cf	unwind_protect_cleanup
op	,
--	 
cf	end_unwind_protect

cf	endfunction

"#,
    ),
    (
        r#"verilog/w10-probe"#,
        r#"verilog"#,
        false,
        r#"// line comment TODO
/* block */
`timescale 1ns / 1ps
`define WIDTH 8
`include "defs.vh"
module counter #(parameter N = 8) (
    input wire clk, input rst_n,
    output reg [N-1:0] count
);
    localparam MAX = 8'hFF;
    integer i; real r = 1.5e3;
    wire [3:0] w = 4'b10_10 & 4'd9 | 'hF;
    always @(posedge clk or negedge rst_n) begin
        if (!rst_n) count <= 0;
        else if (count == MAX) count <= {N{1'b0}};
        else count <= count + 1;
        case (count) 2'b00: ; default: ; endcase
        $display("count=%d\n", count);
        for (i = 0; i < 4; i = i + 1) #10 ;
    end
    assign w = ~count[3:0] ^ count[7:4];
    initial begin $finish; end
endmodule"#,
        r#"co	// line comment 
al	TODO

co	/* block */

pp	`timescale 1ns / 1ps

pp	`define WIDTH 8

pp	`include 
fl	"defs.vh"

cf	module
--	 counter #
op	(
dt	parameter
--	 N 
op	=
--	 
dv	8
op	)
--	 
op	(

--	    
dt	input
--	 
dt	wire
--	 clk
op	,
--	 
dt	input
--	 rst_n
op	,

--	    
dt	output
--	 
dt	reg
--	 
op	[
--	N
op	-
dv	1
op	:
dv	0
op	]
--	 count

op	);

--	    
dt	localparam
--	 MAX 
op	=
--	 
bn	8'hFF
op	;

--	    
dt	integer
--	 i
op	;
--	 
dt	real
--	 r 
op	=
--	 
fl	1.5e3
op	;

--	    
dt	wire
--	 
op	[
dv	3
op	:
dv	0
op	]
--	 w 
op	=
--	 
bn	4'b10_10
--	 
op	&
--	 
bn	4'd9
--	 
op	|
--	 
bn	'hF
op	;

--	    
cf	always
--	 
op	@(
kw	posedge
--	 clk 
dt	or
--	 
kw	negedge
--	 rst_n
op	)
--	 
cf	begin

--	        
cf	if
--	 
op	(!
--	rst_n
op	)
--	 count 
op	<=
--	 
dv	0
op	;

--	        
cf	else
--	 
cf	if
--	 
op	(
--	count 
op	==
--	 MAX
op	)
--	 count 
op	<=
--	 
op	{
--	N
op	{
bn	1'b0
op	}};

--	        
cf	else
--	 count 
op	<=
--	 count 
op	+
--	 
dv	1
op	;

--	        
cf	case
--	 
op	(
--	count
op	)
--	 
bn	2'b00
op	:
--	 
op	;
--	 
cf	default
op	:
--	 
op	;
--	 
cf	endcase

--	        
bu	$display
op	(
st	"count=%d
ch	\\n
st	"
op	,
--	 count
op	);

--	        
cf	for
--	 
op	(
--	i 
op	=
--	 
dv	0
op	;
--	 i 
op	<
--	 
dv	4
op	;
--	 i 
op	=
--	 i 
op	+
--	 
dv	1
op	)
--	 
bn	#10
--	 
op	;

--	    
cf	end

--	    
kw	assign
--	 w 
op	=
--	 
op	~
--	count
op	[
dv	3
op	:
dv	0
op	]
--	 
op	^
--	 count
op	[
dv	7
op	:
dv	4
op	];

--	    
cf	initial
--	 
cf	begin
--	 
bu	$finish
op	;
--	 
cf	end

cf	endmodule

"#,
    ),
    (
        r#"systemverilog/w10-probe"#,
        r#"systemverilog"#,
        false,
        r#"// TODO: SystemVerilog
`timescale 1ns/1ps
`define WIDTH 8
`include "defs.svh"
package demo_pkg;
  typedef enum logic [1:0] {IDLE, BUSY} state_t;
  typedef struct packed { bit ok; int count; } packet_t;
endpackage
interface bus_if(input logic clk);
  logic [7:0] data;
  modport sink (input clk, data);
endinterface
module sample(input logic clk, rst, output logic [7:0] q);
  timeunit 1ns; timeprecision 1ps;
  always_ff @(posedge clk or negedge rst) begin
    if (!rst) q <= '0;
    else q <= 8'hFF + 4'b10_10 + 12'sd3;
  end
  always_comb begin
    unique case (q)
      0: $display("q=%0h", q);
      default: $finish;
    endcase
  end
  assert property (@(posedge clk) rst |-> ##1 q != 'x);
  initial #10ns $display($bits(q), $clog2(8), $urandom_range(1, 8));
endmodule
class Packet #(parameter int N = 8);
  rand bit [N-1:0] data;
  constraint nonzero { data inside {[1:15]}; }
endclass
/* block */"#,
        r#"co	// 
al	TODO
co	: SystemVerilog

pp	`timescale
--	 
dv	1
--	ns
op	/
dv	1
--	ps

pp	`define
--	 WIDTH 
dv	8

pp	`include
--	 
st	"defs.svh"

cf	package
--	 demo_pkg
op	;

--	  
dt	typedef
--	 
dt	enum
--	 
dt	logic
--	 
op	[
dv	1
op	:
dv	0
op	]
--	 
op	{
--	IDLE
op	,
--	 BUSY
op	}
--	 state_t
op	;

--	  
dt	typedef
--	 
dt	struct
--	 
dt	packed
--	 
op	{
--	 
dt	bit
--	 ok
op	;
--	 
dt	int
--	 count
op	;
--	 
op	}
--	 packet_t
op	;

cf	endpackage

cf	interface
--	 
fu	bus_if
op	(
dt	input
--	 
dt	logic
--	 clk
op	);

--	  
dt	logic
--	 
op	[
dv	7
op	:
dv	0
op	]
--	 
ot	data
op	;

--	  
kw	modport
--	 
fu	sink
--	 
op	(
dt	input
--	 clk
op	,
--	 
ot	data
op	);

cf	endinterface

cf	module
--	 
fu	sample
op	(
dt	input
--	 
dt	logic
--	 clk
op	,
--	 rst
op	,
--	 
dt	output
--	 
dt	logic
--	 
op	[
dv	7
op	:
dv	0
op	]
--	 q
op	);

--	  
kw	timeunit
--	 
dv	1
--	ns
op	;
--	 
kw	timeprecision
--	 
dv	1
--	ps
op	;

--	  
cf	always_ff
--	 
op	@(
kw	posedge
--	 clk 
kw	or
--	 
kw	negedge
--	 rst
op	)
--	 
cf	begin

--	    
cf	if
--	 
op	(!
--	rst
op	)
--	 q 
op	<=
--	 '0
op	;

--	    
cf	else
--	 q 
op	<=
--	 
bn	8'hFF
--	 
op	+
--	 
bn	4'b10_10
--	 
op	+
--	 
dv	12
--	'sd3
op	;

--	  
cf	end

--	  
cf	always_comb
--	 
cf	begin

--	    
cf	unique
--	 
cf	case
--	 
op	(
--	q
op	)

--	      
dv	0
op	:
--	 
bu	$display
op	(
st	"q=%0h"
op	,
--	 q
op	);

--	      
cf	default
op	:
--	 
bu	$finish
op	;

--	    
cf	endcase

--	  
cf	end

--	  
kw	assert
--	 
cf	property
--	 
op	(@(
kw	posedge
--	 clk
op	)
--	 rst 
op	|->
--	 #
bn	#1
--	 q 
op	!=
--	 'x
op	);

--	  
cf	initial
--	 
bn	#10
--	ns 
bu	$display
op	(
bu	$bits
op	(
--	q
op	),
--	 
bu	$clog2
op	(
dv	8
op	),
--	 
bu	$urandom_range
op	(
dv	1
op	,
--	 
dv	8
op	));

cf	endmodule

cf	class
--	 Packet #
op	(
dt	parameter
--	 
dt	int
--	 N 
op	=
--	 
dv	8
op	);

--	  
kw	rand
--	 
dt	bit
--	 
op	[
--	N
op	-
dv	1
op	:
dv	0
op	]
--	 
ot	data
op	;

--	  
kw	constraint
--	 nonzero 
op	{
--	 
ot	data
--	 
kw	inside
--	 
op	{[
dv	1
op	:
dv	15
op	]};
--	 
op	}

cf	endclass

co	/* block */

"#,
    ),
    (
        r#"vhdl/w10-probe"#,
        r#"vhdl"#,
        false,
        r#"-- comment TODO
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
entity counter is
  generic (N : integer := 8);
  port (clk, rst : in std_logic; q : out unsigned(N-1 downto 0));
end entity counter;
architecture rtl of counter is
  signal cnt : unsigned(N-1 downto 0) := (others => '0');
  constant MAX : integer := 16#FF# + 2#1010# + 1_000 + 1.5e3;
  type state_t is (IDLE, RUN);
begin
  process (clk, rst)
    variable v : boolean := true;
  begin
    if rst = '1' then cnt <= (others => '0');
    elsif rising_edge(clk) and not v then cnt <= cnt + 1;
    end if;
    case cnt is when "0000" => null; when others => null; end case;
    report "value" severity note;
    for i in 0 to 3 loop exit; end loop;
  end process;
  q <= cnt; x <= X"1F"; y <= B"1010";
end architecture rtl;"#,
        r#"co	-- comment 
al	TODO

kw	library
--	 ieee;

kw	use
--	 ieee
ot	.
--	std_logic_1164
ot	.
kw	all
--	;

kw	use
--	 ieee
ot	.
--	numeric_std
ot	.
kw	all
--	;

cf	entity
--	 
dv	counter
--	 
kw	is

--	  
cf	generic
--	 (N 
ot	:
--	 
dt	integer
--	 
ot	:=
--	 
dv	8
--	);

--	  
cf	port
--	 (clk
ot	,
--	 rst 
ot	:
--	 
kw	in
--	 
dt	std_logic
--	; q 
ot	:
--	 
kw	out
--	 
dt	unsigned
--	(N
ot	-
dv	1
--	 
ot	downto
--	 
dv	0
--	));

cf	end entity counter;

cf	architecture
--	 
dv	rtl
--	 
kw	of
--	 
fu	counter
--	 
kw	is

--	  
ot	signal
--	 cnt 
ot	:
--	 
dt	unsigned
--	(N
ot	-
dv	1
--	 
ot	downto
--	 
dv	0
--	) 
ot	:=
--	 (
ot	others
--	 
ot	=>
--	 
bn	'0'
--	);

--	  
ot	constant
--	 MAX 
ot	:
--	 
dt	integer
--	 
ot	:=
--	 
dv	16
ot	#
bn	FF
ot	#
--	 
ot	+
--	 
dv	2
ot	#
bn	1010
ot	#
--	 
ot	+
--	 
dv	1_000
--	 
ot	+
--	 
dv	1
ot	.
dv	5
fl	e3
--	;

--	  
ot	type
--	 state_t 
ot	is
--	 (IDLE
ot	,
--	 RUN);

cf	begin

--	  
sc	process
--	 (clk
ot	,
--	 rst)

--	    
ot	variable
--	 v 
ot	:
--	 
dt	boolean
--	 
ot	:=
--	 
kw	true
--	;

--	  
sc	begin

--	    
cf	if
--	 rst 
ot	=
--	 
bn	'1'
--	 
cf	then
--	 cnt 
ot	<=
--	 (
ot	others
--	 
ot	=>
--	 
bn	'0'
--	);

--	    
cf	elsif
--	 
kw	rising_edge
--	(clk) 
kw	and
--	 
kw	not
--	 v 
cf	then
--	 cnt 
ot	<=
--	 cnt 
ot	+
--	 
dv	1
--	;

--	    
cf	end if;

--	    
cf	case
--	 cnt 
kw	is
--	 
cf	when
--	 
st	"0000"
--	 
ot	=>
--	 
kw	null
--	; 
cf	when
--	 
kw	others
--	 
ot	=>
--	 
kw	null
--	; 
cf	end case;

--	    
kw	report
--	 
st	"value"
--	 
kw	severity
--	 
kw	note
--	;

--	    
cf	for
--	 i 
kw	in
--	 
dv	0
--	 
ot	to
--	 
dv	3
--	 
cf	loop
--	 
cf	exit
--	; 
cf	end loop;

--	  
sc	end process;

--	  q 
ot	<=
--	 cnt; x 
ot	<=
--	 X
st	"1F"
--	; y 
ot	<=
--	 B
st	"1010"
--	;

cf	end architecture rtl;

"#,
    ),
    (
        r#"nasm/w10-probe"#,
        r#"nasm"#,
        false,
        r#"; comment TODO
section .data
    msg db "Hello, World", 0x0A, 0
    len equ $ - msg
    val dw 10h, 0b101, 17q, 1.5e3
section .text
global _start
extern printf
%define SYS_WRITE 1
%macro PRINT 2
    mov rax, %1
%endmacro
_start:
    mov rax, SYS_WRITE
    mov rdi, 1
    lea rsi, [rel msg + 4*rcx]
    mov edx, len
    syscall
.loop:
    dec ecx
    jnz .loop
    push qword [rbp-8]
    xor eax, eax
    ret"#,
        r#"co	; comment 
al	TODO

kw	section
--	 
fu	.data

--	    msg 
dt	db
--	 
st	"Hello, World"
op	,
--	 
bn	0x0A
op	,
--	 
dv	0

--	    len 
dt	equ
--	 
op	$
--	 
op	-
--	 msg

--	    val 
dt	dw
--	 
bn	10h
op	,
--	 
bn	0b101
op	,
--	 
bn	17q
op	,
--	 
fl	1.5e3

kw	section
--	 
fu	.text

kw	global
--	 _start

kw	extern
--	 printf

ot	%define
--	 SYS_WRITE 
dv	1

ot	%macro
--	 PRINT 
dv	2

--	    
kw	mov
--	 
kw	rax
op	,
--	 
op	%
dv	1

ot	%endmacro

fu	_start:

--	    
kw	mov
--	 
kw	rax
op	,
--	 SYS_WRITE

--	    
kw	mov
--	 
kw	rdi
op	,
--	 
dv	1

--	    
kw	lea
--	 
kw	rsi
op	,
--	 
op	[
kw	rel
--	 msg 
op	+
--	 
dv	4
op	*
kw	rcx
op	]

--	    
kw	mov
--	 
kw	edx
op	,
--	 len

--	    
kw	syscall

fu	.loop:

--	    
kw	dec
--	 
kw	ecx

--	    
cf	jnz
--	 
fu	.loop

--	    
kw	push
--	 
dt	qword
--	 
op	[
kw	rbp
op	-
dv	8
op	]

--	    
kw	xor
--	 
kw	eax
op	,
--	 
kw	eax

--	    
cf	ret

"#,
    ),
    (
        r#"fasm/w10-probe"#,
        r#"fasm"#,
        false,
        r#"format ELF64 executable 3
entry start
include 'io.inc'
segment readable executable
macro save reg { push reg }
struc point x, y { .x dd x
                  .y dd y }
COUNT equ 3
repeat COUNT
  nop
end repeat
start:
  mov eax, 10h  ; TODO: immediate
  MOV RAX, 0x2a
  db 'hi', "world", 0
  dw 17o, 1010b, 1.5
  dq 1.0e3
  lea rdi, [rel message]
  mov byte [rbx+rcx*4-2], -1
  test eax, eax
  jnz .loop
.loop:
  call helper
  ret
helper:
  xor r8d, r8d
  syscall
message db 'a', 0
buffer rb 16
use64
align 16
if defined COUNT
  display 'defined'
end if"#,
        r#"bu	format
--	 ELF64 executable 
dv	3

bu	entry
--	 start

bu	include
--	 
st	'io.inc'

bu	segment
--	 readable executable

pp	macro
--	 save reg 
op	{
--	 
bu	push
--	 reg 
op	}

pp	struc
--	 point x
op	,
--	 y 
op	{
--	 .x 
dt	dd
--	 x

--	                  .y 
dt	dd
--	 y 
op	}

--	COUNT equ 
dv	3

pp	repeat
--	 COUNT

--	  
bu	nop

pp	end
--	 
pp	repeat

fu	start:

--	  
bu	mov
--	 
kw	eax
op	,
--	 
bn	10h
--	  
co	; 
al	TODO
co	: immediate

--	  
bu	MOV
--	 
kw	RAX
op	,
--	 
bn	0x2a

--	  
dt	db
--	 
st	'hi'
op	,
--	 
st	"world"
op	,
--	 
dv	0

--	  
dt	dw
--	 
bn	17o
op	,
--	 
bn	1010b
op	,
--	 
fl	1.5

--	  
dt	dq
--	 
fl	1.0e3

--	  
bu	lea
--	 
kw	rdi
op	,
--	 
op	[
--	rel message
op	]

--	  
bu	mov
--	 
dt	byte
--	 
op	[
kw	rbx
op	+
kw	rcx
op	*
dv	4
op	-
dv	2
op	],
--	 
op	-
dv	1

--	  
bu	test
--	 
kw	eax
op	,
--	 
kw	eax

--	  
cf	jnz
--	 
op	.
--	loop

fu	.loop:

--	  
cf	call
--	 helper

--	  
cf	ret

fu	helper:

--	  
bu	xor
--	 r8d
op	,
--	 r8d

--	  
cf	syscall

--	message 
dt	db
--	 
st	'a'
op	,
--	 
dv	0

--	buffer 
dt	rb
--	 
dv	16

bu	use64

bu	align
--	 
dv	16

pp	if
--	 
op	defined
--	 COUNT

--	  
pp	display
--	 
st	'defined'

pp	end
--	 
pp	if

"#,
    ),
    (
        r#"gnuassembler/w10-probe"#,
        r#"gnuassembler"#,
        false,
        r#"# comment TODO
/* block */
// line
    .section .text
    .globl _start
    .type _start, @function
_start:
    movq $60, %rax      # exit
    movl $0x1F, %edi
    leaq msg(%rip), %rsi
    addl $-1, (%rbx,%rcx,4)
1:  jmp 1b
    .data
msg: .asciz "Hello\n"
    .byte 'a', 0b101, 017
    .equ LEN, . - msg"#,
        r#"co	# comment 
al	TODO

co	/* block */

op	//
--	 line

--	    
kw	.section
--	 
kw	.text

--	    
kw	.globl
--	 _start

--	    
kw	.type
--	 _start
op	,
--	 
co	@function

fu	_start:

--	    
kw	movq
--	 
dv	$60
op	,
--	 
op	%
kw	rax
--	      
co	# exit

--	    
kw	movl
--	 
dv	$0
--	x1F
op	,
--	 
op	%
kw	edi

--	    
kw	leaq
--	 msg
op	(%
kw	rip
op	),
--	 
op	%
kw	rsi

--	    
kw	addl
--	 $
op	-
dv	1
op	,
--	 
op	(%
kw	rbx
op	,%
kw	rcx
op	,
dv	4
op	)

fu	1:
--	  
cf	jmp
--	 
dv	1
--	b

--	    
kw	.data

fu	msg:
--	 
kw	.asciz
--	 
st	"Hello
sc	\\n
st	"

--	    
kw	.byte
--	 
ch	'a'
op	,
--	 
bn	0b101
op	,
--	 
bn	017

--	    
kw	.equ
--	 LEN
op	,
--	 . 
op	-
--	 msg

"#,
    ),
];
