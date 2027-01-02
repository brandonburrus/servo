import hljs, { type Mode } from "highlighter";

/** Languages that the highlighter's makers have no grammar for, in few words: enough to tell words, texts, numbers, and comments apart. */
const words = (text: string) => text.split(" ");
const line = (begin: string | RegExp): Mode => ({ scope: "comment", begin, end: /$/ });
const block = (begin: string | RegExp, end: string | RegExp): Mode => ({ scope: "comment", begin, end });
const text = (sign: string, more: Partial<Mode> = {}): Mode => ({ scope: "string", begin: sign, end: sign, illegal: /\n/, contains: [{ begin: /\\[^]/ }], ...more });
const NUMBER: Mode = { scope: "number", begin: /\b(?:0x[\da-f_]+|0b[01_]+|0o[0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:e[+-]?\d+)?)\b/i, relevance: 0 };
/** In SQL and its kin a quote in a text is written twice, and a text can have many lines. */
const SAID_TWICE: Mode = { scope: "string", begin: "'", end: "'", contains: [{ begin: "''" }] };
const NAMED = (word: string): Mode => ({ begin: [new RegExp(`\\b(?:${word})\\b`), /\s+/, /[\w$]+/], beginScope: { 1: "keyword", 3: "title.function" } });
const TYPED = (word: string): Mode => ({ begin: [new RegExp(`\\b(?:${word})\\b`), /\s+/, /[\w$]+/], beginScope: { 1: "keyword", 3: "title.class" } });

const add = (name: string, aliases: string[], of: Mode & { case_insensitive?: boolean }) => hljs.registerLanguage(aliases[0]!, () => ({ name, aliases: aliases.slice(1), ...of }));

add("HCL", ["terraform", "hcl", "tf", "tfvars", "opentofu"], {
  keywords: { literal: words("true false null"), keyword: words("for in if else endif endfor") },
  contains: [
    line("#"), line("//"), block("/\\*", "\\*/"),
    { scope: "string", begin: /<<-?\s*(\w+)/, end: /^[ \t]*[A-Z_]+$/ },
    { scope: "string", begin: '"', end: '"', contains: [{ begin: /\\[^]/ }, { scope: "subst", begin: /\$\{/, end: /\}/, keywords: { literal: words("true false null") } }] },
    { scope: "attr", begin: /(?<![\w-])[\w-]+(?=[ \t]*=(?![=>]))/ },
    { scope: "keyword", begin: /^[ \t]*[\w-]+(?=(?:[ \t]+"[^"\n]*")*[ \t]*\{)/m },
    NUMBER,
  ],
});
add("Crontab", ["crontab", "cron"], {
  contains: [
    line(/^[ \t]*#/),
    { begin: [/^[ \t]*[A-Z_a-z]\w*/, /\s*=/], beginScope: { 1: "attr", 2: "operator" }, end: /$/, contains: [{ scope: "string", begin: /\S/, end: /$/ }] },
    { scope: "keyword", begin: /^[ \t]*@\w+/ },
    { scope: "number", begin: /^[ \t]*(?:[\d*/,?LW#A-Za-z-]+[ \t]+){4}[\d*/,?LW#A-Za-z-]+(?=\s)/ },
  ],
});
add("Git ignore", ["gitignore", "ignore", "dockerignore", "npmignore"], {
  contains: [line(/^#/), { scope: "keyword", begin: /^!/ }, { scope: "operator", begin: /\*+|\?/ }, { scope: "string", begin: /\[/, end: /\]/ }, { scope: "operator", begin: /\/$/ }],
});
add("Syslog", ["syslog"], {
  contains: [
    { scope: "number", begin: /^(?:<\d+>\d*\s*)?(?:[A-Z][a-z]{2}\s+\d+ [\d:]{8}|\d{4}-\d\d-\d\d[T ][\d:.+Z-]+)/ }, { scope: "attr", begin: /(?<![\w./@-])[\w./@-]+(?=(?:\[\d+\])?: )/ }, { scope: "string", begin: '"', end: '"', illegal: /\n/ },
  ],
});
add("BibTeX", ["bibtex", "bib", "biblatex"], {
  contains: [
    line(/^[ \t]*%/),
    { begin: [/@\w+/, /\s*[{(]\s*/, /[^\s,{}]*/], beginScope: { 1: "keyword", 3: "title.class" } },
    { scope: "attr", begin: /^[ \t]*[\w-]+(?=[ \t]*=)/m }, { scope: "string", begin: '"', end: '"' }, NUMBER,
  ],
});
add("MIME", ["mime", "eml", "email"], {
  contains: [
    { scope: "title.class", begin: /^--[^\s-][^\n]*/ }, { begin: [/^[A-Za-z][\w-]*/, /:/], beginScope: { 1: "attr", 2: "punctuation" } },
    { scope: "attr", begin: /(?<![\w-])[\w-]+(?==)/ }, { scope: "string", begin: '"', end: '"', illegal: /\n/ },
  ],
});
add("reStructuredText", ["rst", "restructuredtext", "rest"], {
  contains: [
    { scope: "section", begin: /^(?:([=\-`:'"~^_*+#<>.])\1{2,}\n)?\S[^\n]*\n([=\-`:'"~^_*+#<>.])\2{2,}$/ },
    { begin: [/^[ \t]*\.\. /, /[\w:-]+::/], beginScope: { 1: "punctuation", 2: "keyword" } }, line(/^[ \t]*\.\. (?![_|[])/),
    { scope: "attr", begin: /^[ \t]+:[\w -]+:/ }, { scope: "string", begin: /``/, end: /``/ }, { scope: "keyword", begin: /:[\w:-]+:(?=`)/ },
    { scope: "string", begin: /`/, end: /`_{0,2}/, illegal: /\n\n/ }, { scope: "type", begin: /\*\*(?=\S)/, end: /\*\*/, illegal: /\n\n/ }, { scope: "bullet", begin: /^[ \t]*(?:[-*+•]|\d+\.|#\.)(?= )/ },
  ],
});
add("Solidity", ["solidity", "sol"], {
  keywords: {
    keyword: words("pragma solidity import from as contract interface library abstract is using for function constructor modifier event error struct enum mapping returns return if else while do break continue emit new delete try catch revert require assert unchecked assembly public private internal external view pure payable constant immutable virtual override memory storage calldata indexed anonymous receive fallback"),
    type: words("address bool string bytes byte int uint fixed ufixed"), literal: words("true false wei gwei ether seconds minutes hours days weeks"), built_in: words("msg block tx abi this super keccak256 sha256 ecrecover selfdestruct gasleft blockhash"),
  },
  contains: [
    line("//"), block("/\\*", "\\*/"), text('"'), text("'"), { scope: "type", begin: /\b(?:u?int\d+|bytes\d+)\b/ }, TYPED("contract|interface|library|struct|enum"), NAMED("function|modifier|event|error"), NUMBER,
  ],
});
add("Zig", ["zig"], {
  keywords: {
    keyword: words("addrspace align allowzero and anyframe anytype asm async await break callconv catch comptime const continue defer else enum errdefer error export extern fn for if inline linksection noalias noinline nosuspend opaque or orelse packed pub resume return struct suspend switch test threadlocal try union unreachable usingnamespace var volatile while"),
    type: words("void bool noreturn type anyerror anyopaque comptime_int comptime_float isize usize f16 f32 f64 f80 f128 c_int c_uint c_long c_char"), literal: words("true false null undefined"),
  },
  contains: [line("//"), line(/\\\\/), text('"'), text("'"), { scope: "built_in", begin: /@\w+/ }, { scope: "type", begin: /\b[iu]\d+\b/ }, NAMED("fn"), NUMBER],
});
add("GDScript", ["gdscript", "gd", "godot"], {
  keywords: {
    keyword: words("and as assert await break breakpoint class class_name const continue elif else enum extends for func if in is match not or pass preload return self signal static super var void when while yield"),
    type: words("bool int float String Vector2 Vector2i Vector3 Vector3i Color Array Dictionary Node Node2D Node3D Callable Signal Object Rect2 Transform2D Transform3D Basis Quaternion NodePath StringName"),
    literal: words("true false null PI TAU INF NAN"),
  },
  contains: [line("#"), { scope: "string", begin: '"""', end: '"""' }, text('"'), text("'"), { scope: "meta", begin: /@\w+/ }, { scope: "variable", begin: /[$%][\w/]+/ }, NAMED("func"), TYPED("class|class_name|extends"), NUMBER],
});
add("PL/SQL", ["plsql", "pl/sql", "pls", "pks", "pkb"], {
  case_insensitive: true,
  keywords: {
    keyword: words("declare begin end exception when then else elsif if loop while for in out nocopy exit continue return is as create or replace procedure function package body trigger before after each row on of cursor open fetch close into bulk collect forall limit select insert update delete merge using matched values set from where and not null like between exists group by order having union all distinct commit rollback savepoint raise pragma constant default type record table index subtype ref execute immediate case with join left right inner outer grant revoke to drop alter view sequence"),
    type: words("varchar2 nvarchar2 varchar char number integer pls_integer binary_integer boolean date timestamp interval clob blob nclob raw long rowid float"), literal: words("true false sqlcode sqlerrm sysdate systimestamp"),
  },
  contains: [line("--"), block("/\\*", "\\*/"), SAID_TWICE, { scope: "type", begin: /%(?:type|rowtype)\b/ }, { scope: "built_in", begin: /\b(?:dbms|utl)_\w+(?=\.)/ }, NAMED("procedure|function"), NUMBER],
});
add("Apex", ["apex"], {
  case_insensitive: true,
  keywords: {
    keyword: words("abstract after before break catch class continue delete do else enum extends final finally for get global if implements insert instanceof interface merge new on override private protected public return set sharing static switch testmethod throw transient trigger try undelete update upsert virtual void webservice when while with without inherited"),
    type: words("blob boolean date datetime decimal double id integer list long map object set sobject string time"), literal: words("true false null this super"),
  },
  contains: [
    line("//"), block("/\\*", "\\*/"), text("'"), { scope: "meta", begin: /@\w+/ }, TYPED("class|interface|enum|trigger"),
    { begin: /\[\s*(?=select|find)/, end: /\]/, keywords: { keyword: words("select from where and or not in like limit order by group having asc desc nulls first last offset find returning") }, contains: [text("'"), { scope: "variable", begin: /:\s*\w+/ }, NUMBER] }, NUMBER,
  ],
});
add("ABAP", ["abap"], {
  case_insensitive: true,
  keywords: {
    $pattern: /[\w-]+/,
    keyword: words("report data types type ref to constants class endclass method endmethod methods class-methods class-data interface endinterface public private protected section definition implementation create object call function endfunction form endform perform using changing importing exporting returning raising value if elseif else endif case when endcase do enddo while endwhile loop at endloop into appending select single from where and or not inner join on order by group endselect insert update modify delete append read table with key write clear refresh free move check exit continue return try catch endtry raise exception start-of-selection end-of-selection parameters select-options begin of end occurs standard sorted hashed line lines assigning field-symbols is initial bound assigned new cond switch conv corresponding for in let then message commit work rollback include final abstract inheriting redefinition like default optional obligatory up rows"),
    type: words("i c n d t f p x string xstring decfloat16 decfloat34 int8 abap_bool"), literal: words("abap_true abap_false sy-subrc sy-tabix sy-index sy-datum sy-uzeit sy-uname"),
  },
  contains: [line(/^\*/), line('"'), text("'", { contains: [{ begin: "''" }] }), { scope: "string", begin: /\|/, end: /\|/, illegal: /\n/, contains: [{ begin: /\{/, end: /\}/, scope: "subst" }] }, text("`"), { scope: "variable", begin: /<\w+>/ }, NUMBER],
});
add("Forth", ["forth", "fth", "4th"], {
  case_insensitive: true,
  keywords: {
    $pattern: /[^\s]+/,
    keyword: words("if else then begin until while repeat again do ?do loop +loop leave unloop exit recurse case of endof endcase does> ; :noname immediate postpone literal [ ] ['] [char] char"),
    built_in: words("dup drop swap over rot -rot nip tuck 2dup 2drop 2swap 2over ?dup pick roll >r r> r@ @ ! c@ c! +! 2@ 2! , c, allot here cells cell+ chars char+ . .s u. emit cr space spaces type key accept variable constant create value to abs negate min max mod /mod and or xor not invert i j words see bye execute count fill move depth + - * / = < > <> 0= 0< 0> 1+ 1- 2* 2/"),
    literal: words("true false base decimal hex"),
  },
  contains: [
    line(/(?:^|(?<=\s))\\(?=\s|$)/), block(/(?:^|(?<=\s))\((?=\s)/, /\)/), { scope: "string", begin: /(?:^|(?<=\s))(?:[.sc]|abort)?" /, end: '"', illegal: /\n/ },
    { begin: [/(?:^|(?<=\s)):/, /\s+/, /\S+/], beginScope: { 1: "keyword", 3: "title.function" } }, { scope: "number", begin: /(?<!\S)[-$#%]?\d[\da-f.]*(?!\S)/ },
  ],
});
add("APL", ["apl", "dyalog"], {
  contains: [
    line("⍝"), { scope: "string", begin: "'", end: "'", illegal: /\n/ }, { scope: "string", begin: '"', end: '"', illegal: /\n/ }, { scope: "number", begin: /¯?\d[\d.]*(?:[eE]¯?\d+)?(?:J¯?[\d.]+)?/ }, { scope: "built_in", begin: /[⎕⍞]\w*/ },
    { scope: "variable.language", begin: /[⍺⍵∇]{1,2}/ }, { scope: "keyword", begin: /:\w+|[←→◊⋄]/ }, { scope: "title.function", begin: /[+\-×÷⌈⌊*⍟|!○~∨∧⍱⍲<≤=≥>≠⍴,⍪⌽⊖⍉↑↓⊂⊃⊆∊⍷⍸⌷⍋⍒⍳∪∩⊥⊤⌹⍎⍕≡≢⊢⊣?]/ }, { scope: "operator", begin: /[/\\⌿⍀¨⍨⍣∘⍤⍥.@⌸⌺⍠&]/ },
  ],
});
add("DOT", ["dot", "graphviz", "gv"], {
  keywords: { keyword: words("digraph graph subgraph node edge strict") },
  contains: [line("//"), line(/^#/), block("/\\*", "\\*/"), { scope: "attr", begin: /\b\w+(?=[ \t]*=)/ }, { scope: "string", begin: '"', end: '"', contains: [{ begin: /\\[^]/ }] }, { scope: "operator", begin: /-[->]/ }, NUMBER],
});
add("PlantUML", ["plantuml", "puml", "uml"], {
  keywords: {
    keyword: words("actor participant boundary control entity database collections queue usecase class interface abstract enum annotation component node package namespace folder frame cloud rectangle state object start stop end if then else elseif endif while endwhile repeat fork again alt opt loop par break critical group note over left right of as activate deactivate destroy create return autonumber skinparam title header footer legend hide show partition extends implements top to bottom direction"),
  },
  contains: [line(/^[ \t]*'/), block("/'", "'/"), { scope: "meta", begin: /^[ \t]*[@!]\w+/ }, { scope: "string", begin: '"', end: '"', illegal: /\n/ }, { scope: "operator", begin: /(?<![-.~=<*o|#x])[<*o|#x]{0,3}[-.~=]{1,9}(?:\[[^\]\n]{0,80}\]|up|down|left|right)?[-.~=]{0,9}[>*o|x\\/]{1,3}|<[-.]{1,9}/ }, { scope: "attr", begin: /:[^:;\n]{1,300}[:;]/ }],
});
add("PEM", ["pem", "crt", "cer", "key", "pgp", "asc"], { contains: [{ scope: "keyword", begin: /^-----[^\n]+-----/ }, { scope: "attr", begin: /^[\w-]+(?=: )/ }] });
add("Environment", ["dotenv", "env", "npmrc", "envrc"], {
  contains: [line(/^[ \t]*[#;]/), { begin: [/^[ \t]*(?:export\s+)?/, /[\w.:/@-]+/, /\s*=/], beginScope: { 1: "keyword", 2: "attr", 3: "operator" } }, { scope: "string", begin: /(?<==)\S/, end: /$/ }],
});
hljs.registerAliases(["wat", "wast"], { languageName: "wasm" });
hljs.registerAliases(["jsonl", "ndjson", "json5"], { languageName: "json" });
hljs.registerAliases(["adoc"], { languageName: "asciidoc" });
hljs.registerAliases(["octave"], { languageName: "matlab" });

export default hljs;
