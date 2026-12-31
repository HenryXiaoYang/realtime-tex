-- rtex-capture.lua: Lua side of rtex-capture.sty.
--
-- Units: the regions the fast server can re-typeset in isolation. A unit is a top-level
-- paragraph (kind "par"; it may contain display math, footnotes and a trailing block
-- environment), a block environment started in vertical mode (kind "env": lists, quote,
-- center, floats, theorem-like environments) or a sectioning command (kind "heading"). Every
-- node created while a unit is open carries the `rtex_unit` attribute, so at shipout the unit's
-- rows (hlists reached through vlists only) are found wherever the page builder put them.
local C = { seq = 0, stack = {}, begins = {}, paras = {}, page = 0, units = {}, uid = 0, cur = nil, env_depth = 0 }
local json = dofile(kpse.find_file("rtex-json.lua", "lua") or "rtex-json.lua")
local dl = dofile(kpse.find_file("rtex-dl.lua", "lua") or "rtex-dl.lua")
-- picture cache mechanics shared with the live server (rtex-pic.lua, rtex-pic.tex)
local P = dofile(kpse.find_file("rtex-pic.lua", "lua") or "rtex-pic.lua")
local counters = dofile(kpse.find_file("rtex-counters.lua", "lua") or "rtex-counters.lua")
local macros = dofile(kpse.find_file("rtex-macros.lua", "lua") or "rtex-macros.lua")

local INT_PARAMS = { "looseness", "tolerance", "pretolerance", "hyphenpenalty", "exhyphenpenalty",
  "adjdemerits", "doublehyphendemerits", "finalhyphendemerits", "linepenalty", "lastlinefit",
  "language", "lefthyphenmin", "righthyphenmin", "uchyph", "interlinepenalty", "clubpenalty",
  "widowpenalty", "adjustspacing", "protrudechars", "hangafter" }
local DIM_PARAMS = { "hsize", "parindent", "emergencystretch", "lineskiplimit", "hangindent", "mathsurround" }
local GLUE_PARAMS = { "leftskip", "rightskip", "parfillskip", "baselineskip", "lineskip", "spaceskip", "xspaceskip" }
C.INT_PARAMS, C.DIM_PARAMS, C.GLUE_PARAMS = INT_PARAMS, DIM_PARAMS, GLUE_PARAMS

-- Block environments that open a unit when begun in vertical mode. Extra names (theorem-like
-- environments) come from $RTEX_UNIT_ENVS.
C.BLOCK_ENVS = { "itemize", "enumerate", "description", "quote", "quotation", "verse", "center",
  "flushleft", "flushright", "figure", "figure*", "table", "table*", "abstract", "tabbing",
  "proof", "verbatim", "verbatim*", "lstlisting", "Verbatim", "alltt", "thebibliography",
  "IEEEkeywords", "IEEEdescription", "tikzpicture", "circuitikz", "pgfpicture" }
C.HEADINGS = { "part", "chapter", "section", "subsection", "subsubsection", "paragraph", "subparagraph" }
local TWO_PAR_HEADINGS = { part = true, chapter = true }
local UNSET = -0x7FFFFFFF

local function macro(name)
  local ok, v = pcall(token.get_macro, name)
  if ok then return v end
  return nil
end
local IFTRUE_MODE = token.create("iftrue").mode
local function iftrue(name)
  local ok, t = pcall(token.create, name)
  return ok and t and t.mode == IFTRUE_MODE or false
end

-- What changed since the previous unit: counters, tracked macros and \the<counter> formats are
-- recorded as deltas against prev_counters, prev_macros and prev_thefmt. Those three are
-- reassigned here and in C.begin_document, which is why this section stays in this file: a
-- sibling file would get them by value.

-- LaTeX counters (\cl@@ckpt, the \include checkpoint list every \newcounter extends) and count
-- registers named like them (rtex-counters.lua).
local counter_names = {}
local function read_counters()
  local v = {}
  for i = 1, #counter_names do
    local n = counter_names[i]
    local ok, c = pcall(tex.getcount, "c@" .. n)
    if ok then v[n] = c end
  end
  return v
end
local prev_counters = {}
-- delta against the previous unit's snapshot (units are written in document order)
local function counter_delta()
  local now = read_counters()
  local d = {}
  for k, v in pairs(now) do if prev_counters[k] ~= v then d[k] = v end end
  prev_counters = now
  return d
end
-- Macros the document body (re)defines (\renewcommand{\arraystretch}{1.6} before a table,
-- \def\H{4} before a picture): their meaning at each unit is captured like the counters and
-- replayed by the server, so a setting changed mid-document reaches the fast path at the right
-- place. The names come from scanning the document's source files for definitions; the words
-- LaTeX puts into captions, headings and environments are always among them, because babel and
-- KOMA-Script change them without one (\selectlanguage, \renewcaptionname).
local tracked_macros = { "arraystretch", "baselinestretch", "figurename", "tablename", "partname",
  "chaptername", "abstractname", "proofname", "refname", "bibname", "@makefnmark", "languagename", "today" }
local prev_macros = {}
-- The macros that \appendix, \frontmatter, \mainmatter and \backmatter set: the word before a
-- chapter's number, the switch that turns the number off, ... Every class has its own, so they
-- are read from the bodies of those commands and of the ones they wrap (hyperref's \HyOrg@appendix,
-- memoir's \@memfront).
local function scan_matter_command(name, seen, done)
  local body = not done[name] and macro(name)
  if not body then return end
  done[name] = true
  for _, set in ipairs({ "\\[gex]?def", "\\let", "\\renewcommand%s*%*?%s*{?" }) do
    for n in body:gmatch(set .. "%s*\\([%a@]+)") do seen[n] = true end
  end
  for n in body:gmatch("\\([%a@]+)") do
    local switch = n:match("^(.+)true$") or n:match("^(.+)false$")
    if switch then seen["if" .. switch] = true end
    if n:find("appendix", 1, true) or n:find("matter", 1, true) or n:find("mem", 1, true) then
      scan_matter_command(n, seen, done)
    end
  end
  scan_matter_command(name .. " code", seen, done) -- made with \NewDocumentCommand (KOMA-Script)
end
-- Glossary entries the source defines (\newglossaryentry, \newacronym, \newabbreviation):
-- their first-use switch \ifglo@<label>@flag is set globally by the first \gls, so the long
-- form appears once; tracked like a macro, it is replayed per unit (and reset after each
-- compile) by the server.
local gls_labels = {}
local function scan_definitions(path, seen, depth)
  if depth > 6 then return end
  -- \input{plot.tikz} reads plot.tikz when there is no plot.tikz.tex
  local f = io.open(path, "r") or io.open((path:gsub("%.tex$", "")), "r")
  if not f then return end
  local text = f:read("*a")
  f:close()
  if not text then return end -- a folder with that name
  -- strip comments (unescaped % to end of line)
  text = text:gsub("\\%%", "\0"):gsub("%%[^\n]*", ""):gsub("%z", "\\%%")
  -- a \newcommand of the preamble keeps its meaning unless one of the others changes it
  for name in text:gmatch("\\newcommand%*?%s*{?\\(%a+)") do
    if not macros.meaning(name) then seen[name] = true end
  end
  for name in text:gmatch("\\renewcommand%*?%s*{?\\(%a+)") do seen[name] = true end
  for name in text:gmatch("\\DeclareRobustCommand%*?%s*{?\\(%a+)") do seen[name] = true end
  for name in text:gmatch("\\providecommand%*?%s*{?\\(%a+)") do seen[name] = true end
  for name in text:gmatch("\\[gex]?def%s*\\(%a+)") do seen[name] = true end
  for name in text:gmatch("\\let%s*\\(%a+)") do seen[name] = true end
  for name in text:gmatch("\\setlength%s*\\(%a+)") do seen[name] = true end
  -- the patterns below are slow on a long body (100 ms on 300 pages): each runs only when
  -- its command occurs at all
  local has = function(cmd) return text:find(cmd, 1, true) end
  for _, cmd in ipairs({ "newglossaryentry", "longnewglossaryentry", "newacronym", "newabbreviation" }) do
    if has("\\" .. cmd) then
      for label in text:gmatch("\\" .. cmd .. "%s*{([%w@:%-_.]+)}") do gls_labels[label] = true end
      for label in text:gmatch("\\" .. cmd .. "%s*%b[]%s*{([%w@:%-_.]+)}") do gls_labels[label] = true end
    end
  end
  if has("\\loadglsentries") then
    for _, pat in ipairs({ "\\loadglsentries%s*{([^}]*)}", "\\loadglsentries%s*%b[]%s*{([^}]*)}" }) do
      for sub in text:gmatch(pat) do
        local sp = sub:match("%.tex$") and sub or (sub .. ".tex")
        scan_definitions(sp, seen, depth + 1)
      end
    end
  end
  for _, cmd in ipairs({ "\\input", "\\subfile" }) do
    if has(cmd) then
      for sub in text:gmatch(cmd .. "%s*{([^}]*)}") do
        local sp = sub:match("%.tex$") and sub or (sub .. ".tex")
        scan_definitions(sp, seen, depth + 1)
      end
    end
  end
  if has("\\include") then
    for sub in text:gmatch("\\include%s*{([^}]*)}") do
      scan_definitions(sub .. ".tex", seen, depth + 1)
    end
  end
end
local function macro_delta()
  local d = {}
  for i = 1, #tracked_macros do
    local n = tracked_macros[i]
    -- a definition local to a group is gone after it
    local m = macros.meaning(n) or (prev_macros[n] and "undefined")
    if m and prev_macros[n] ~= m then d[n] = m; prev_macros[n] = m end
  end
  return d
end
-- \the<counter> formats (\thesection …): \appendix, \renewcommand{\thesection}{…} and
-- \pagenumbering change them mid-document; the server replays them per unit like the counters.
local prev_thefmt = {}
local function thefmt_delta()
  local d = {}
  for i = 1, #counter_names do
    local n = counter_names[i]
    local ok, body = pcall(token.get_macro, "the" .. n)
    if ok and body and prev_thefmt[n] ~= body then d[n] = body; prev_thefmt[n] = body end
  end
  return d
end

-- `last[k]` when it holds the same values as `t`, else `t`, which it then is
local function keep(last, k, t)
  local old = last[k]
  for name, v in pairs(old and t or {}) do
    if old[name] ~= v then old = nil; break end
  end
  last[k] = old or t
  return last[k]
end
-- Most units and paragraphs have the parameters of the one before: they get the same tables,
-- which the capture record's encoder is told of (`shared`).
local shared, last_params, last_glues = {}, {}, {}
local function params()
  local ints, dims, glues = {}, {}, {}
  for _, k in ipairs(INT_PARAMS) do ints[k] = tex.get(k) end
  for _, k in ipairs(DIM_PARAMS) do dims[k] = tex.get(k) end
  for _, k in ipairs(GLUE_PARAMS) do glues[k] = keep(last_glues, k, { tex.getglue(k) }) end
  ints, dims = keep(last_params, "ints", ints), keep(last_params, "dims", dims)
  glues = keep(last_params, "glues", glues)
  shared[ints], shared[dims], shared[glues] = true, true, true
  return ints, dims, glues
end
local function nfss()
  return { enc = macro("f@encoding"), family = macro("f@family"), series = macro("f@series"),
           shape = macro("f@shape"), size = macro("f@size"), baselineskip = macro("f@baselineskip") }
end

-- LaTeX's own measures of the text around a unit, where they are not the document's (inside
-- multicols, landscape, a list): lists and \includegraphics take their widths from them.
local MEASURES = { linewidth = tex.getdimen, columnwidth = tex.getdimen, ["@totalleftmargin"] = tex.getdimen,
  ["@listdepth"] = tex.getcount }
local document_measures = {}
local function measures()
  local changed
  for name, get in pairs(MEASURES) do
    local v = get(name)
    if v ~= document_measures[name] then changed = changed or {}; changed[name] = v end
  end
  return changed
end

function C.setup(opts)
  -- LuaTeX quotes a job name that has spaces ("my file"); the files rtex reads have none
  C.jobname = (opts.jobname:gsub('"', ''))
  C.attr_par = luatexbase.new_attribute("rtex_par")
  C.attr_line = luatexbase.new_attribute("rtex_line")
  C.attr_unit = luatexbase.new_attribute("rtex_unit")
  luatexbase.add_to_callback("pre_linebreak_filter", C.pre_linebreak, "rtex-capture")
  luatexbase.add_to_callback("post_linebreak_filter", C.post_linebreak, "rtex-capture")
  luatexbase.add_to_callback("buildpage_filter", C.build_page, "rtex-capture")
  luatexbase.add_to_callback("pre_output_filter", C.output_begins, "rtex-capture")
  local extra = os.getenv("RTEX_UNIT_ENVS") or ""
  for name in extra:gmatch("[^,%s]+") do C.BLOCK_ENVS[#C.BLOCK_ENVS + 1] = name end
end

-- Font and color state between top-level units. A paragraph that starts inside a group
-- ({\em word} ..., {\bfseries ...}) fires para/begin with that group's font selected; the
-- state the fast server must replay is the one outside the group, i.e. the state left behind by
-- the previous unit (or \begin{document}).
local function snapshot_outer()
  return { level = tex.currentgrouplevel, nfss = nfss(), color = macro("current@color"), font = font.current() }
end
C.outer = nil

-- Called at \begin{document} (counters are all defined by then).
-- catcode table for tokens the capture prints (LaTeX's, with @ a letter): allocated by
-- rtex-capture.sty (\rtexcapturecct)
function C.set_cct(n) C.cct = n; C.picctl = P.new(n) end
C.PICTURE_ENVS = P.PICTURE_ENVS

function C.begin_document()
  document_measures = {}
  document_measures = measures()
  counter_names = counters.names()
  prev_counters = {}
  prev_thefmt = {}
  prev_macros = {}
  local seen = {}
  scan_definitions(C.jobname .. ".tex", seen, 0)
  -- index commands are recorded afresh by each run (index_command)
  os.remove((os.getenv("RTEX_CAPTURE_DIR") or os.getenv("TEXMF_OUTPUT_DIRECTORY") or ".") ..
            "/" .. C.jobname .. ".rtex-idxcmd")
  -- a body-only pass (standby engine) has the preamble in rtex-preamble.tex, the main file's
  -- preamble lines blanked: definitions made there (glossary entries) are read from it
  local pre = kpse.find_file("rtex-preamble.tex")
  if pre then scan_definitions(pre, seen, 0) end
  for name in pairs(seen) do
    local known = false
    for i = 1, #tracked_macros do if tracked_macros[i] == name then known = true end end
    -- only macros (not counters, lengths or primitives): \c@…, \the…, \if… are handled elsewhere
    if not known and not name:match("^the") and not name:match("^if") then tracked_macros[#tracked_macros + 1] = name end
  end
  local matter, done = {}, {}
  for _, name in ipairs({ "appendix", "appendices", "frontmatter", "mainmatter", "backmatter" }) do
    scan_matter_command(name, matter, done)
  end
  -- not the \the<counter> formats (thefmt_delta), the headings (they carry this capture's hooks)
  -- or what is only set for a moment
  for _, name in ipairs(counter_names) do matter["the" .. name] = nil end
  for _, names in ipairs({ C.HEADINGS, tracked_macros, { "protect", "ifif" } }) do
    for _, name in ipairs(names) do matter[name] = nil end
  end
  for name in pairs(matter) do
    if not name:find("^@temp") then tracked_macros[#tracked_macros + 1] = name end
  end
  local labels = {}
  for label in pairs(gls_labels) do labels[#labels + 1] = label end
  table.sort(labels)
  for _, label in ipairs(labels) do tracked_macros[#tracked_macros + 1] = "ifglo@" .. label .. "@flag" end
  C.outer = snapshot_outer()
  -- registered now, after the preamble's packages: this filter sees the page as they leave it
  luatexbase.add_to_callback("pre_shipout_filter", function(b)
    C.shipout(b)
    return true
  end, "rtex-capture")
end

-- Units ------------------------------------------------------------------------------------------
-- A run-in heading (\@xsect) leaves \everypar{\if@noskipsec <set the title>\else \clubpenalty
-- \@clubpenalty \everypar{}\fi}; the paragraph after the title's own one still starts under it.
-- With the title out (\if@noskipsec false) only the \else branch runs: \clubpenalty is the one
-- the lines are built with and \everypar empties itself, which is the default.
local RUNIN_ELSE = "\\else \\clubpenalty \\@clubpenalty \\everypar {}\\fi "
local function unit_everypar()
  local ep = tex.gettoks("everypar")
  if ep:find("^\\if@noskipsec ") and ep:sub(-#RUNIN_ELSE) == RUNIN_ELSE and not iftrue("if@noskipsec") then
    return ""
  end
  return ep
end

local function unit_open(kind, name, set_attr)
  C.uid = C.uid + 1
  local ints, dims, glues = params()
  local u = { uid = C.uid, kind = kind, name = name, file = status.filename, begin_line = tex.inputlineno,
              nest = tex.nest.ptr, seqs = {}, placements = {}, counters = counter_delta(), thefmt = thefmt_delta(), macros = macro_delta(),
              everypar = unit_everypar(), nobreak = iftrue("if@nobreak"),
              afterindent = iftrue("if@afterindent"), noskipsec = iftrue("if@noskipsec"),
              nfss = nfss(), color = macro("current@color"),
              ints = ints, dims = dims, glues = glues, parshape = tex.parshape, measures = measures(),
              attr_set = set_attr }
  C.units[#C.units + 1] = u
  C.cur = u
  -- Global: a paragraph often starts inside a group ({\em word} ..., \begingroup, tabularx's
  -- final typesetting) that closes before its lines are built; a local assignment would be
  -- restored by then and the lines would carry no unit. unit_close resets it.
  if set_attr then tex.setattribute("global", C.attr_unit, C.uid) end
  return u
end
local function unit_close(line)
  local u = C.cur
  if not u then return end
  u.end_line = line or tex.inputlineno
  -- an \input file's last paragraph goes on after it
  if status.filename ~= u.file then u.end_file = status.filename end
  -- counters the unit advanced (values at its end that differ from its start): the session
  -- compares them with what a fast compile of the unit advances
  local now = read_counters()
  local adv = {}
  for k, v in pairs(now) do if prev_counters[k] ~= v and k ~= "page" then adv[k] = v end end
  if next(adv) then u.advanced = adv end
  tex.setattribute("global", C.attr_unit, UNSET)
  C.cur = nil
  if C.outer and tex.currentgrouplevel == C.outer.level then
    C.outer = snapshot_outer()
  elseif C.outer and u.kind == "par" then
    -- a group is still open. {\Large Title\par} opened it itself; \begingroup\small lines above
    -- opened it for many paragraphs, whose state is then its state and not C.outer: the host, which
    -- has the source, tells them apart (group_open_around in layout/install.rs). The state is the
    -- one the paragraph started with, or the one now when it started in a group of its own.
    local at = C.started
    u.group = at.level == tex.currentgrouplevel and { nfss = at.nfss, color = at.color }
      or { nfss = nfss(), color = macro("current@color") }
  end
end

-- A heading the class sets run-in (\paragraph, IEEEtran's \subsubsection): \@xsect leaves
-- \@noskipsec true until the title is put into the next paragraph or list item, whose lines
-- the heading's unit then has. When the heading begins the flag is still false, so it is read
-- when that paragraph or environment begins.
local function note_runin(cur)
  if cur and cur.kind == "heading" and iftrue("if@noskipsec") then cur.runin = true end
end

-- para/begin hook: start of a paragraph (horizontal mode just entered).
function C.parbegin()
  local nest = tex.nest.ptr
  local cur = C.cur
  -- a blank line in unclosed inline math ends the paragraph with TeX's own \par, without its
  -- hooks: the unit still open is that paragraph's
  local last = nest == 1 and C.env_depth == 0 and not C.in_output and cur
    and (cur.kind == "par" or cur.runin) and C.paras[cur.seqs[#cur.seqs]]
  if last and last.nest == 1 then
    unit_close(last.end_line); cur = nil
  end
  note_runin(cur)
  -- a top-level paragraph starting inside a group: font and color from outside the group
  local outer = (nest == 1 and C.outer and tex.currentgrouplevel > C.outer.level) and C.outer or nil
  if nest == 1 and not C.in_output then
    if not cur then
      cur = unit_open("par", nil, true)
      -- the group level its end has if it closes the groups it opens (a list's \par adds one)
      local level = tex.currentgrouplevel + (tex.getcount("@listdepth") > 0 and 1 or 0)
      C.started = { level = level, nfss = cur.nfss, color = cur.color }
      if outer then cur.nfss = outer.nfss; cur.color = outer.color end
    end
  end
  local b = C.begins
  -- drop stale entries from deeper nesting levels that never reached a line break
  while #b > 0 and b[#b].nest > nest do b[#b] = nil end
  b[#b + 1] = {
    line = tex.inputlineno, nest = nest, file = status.filename,
    font = outer and outer.font or font.current(),
    nfss = outer and outer.nfss or nfss(),
    color = outer and outer.color or macro("current@color"),
    mathversion = macro("math@version"),
    nobreak = iftrue("if@nobreak"),
    unit = cur and cur.uid or nil,
  }
end

-- para/after hook: back in vertical mode after \par.
function C.parafter()
  local cur = C.cur
  if not cur or tex.nest.ptr ~= 0 or C.env_depth > 0 then return end
  -- a paragraph unit ends with its paragraph; so does an environment unit whose environment
  -- is over but that lives in a paragraph (a picture: tikz starts one, text may follow it)
  if cur.kind == "par" or cur.kind == "env" or (cur.kind == "heading" and not TWO_PAR_HEADINGS[cur.name]) then unit_close() end
  -- a heading command that ended this paragraph (no blank line before \section): its unit
  -- opens now, after the paragraph's last lines were built and attributed
  local pending = C.pending_heading
  if pending and not C.cur then
    C.pending_heading = nil
    unit_open("heading", pending, true)
  end
end

-- env/<block>/begin and /after hooks (inside and after the environment group).
local DEBUG_ENV = os.getenv("RTEX_DEBUG_ENV")
function C.envbegin(name)
  local cur = C.cur
  if DEBUG_ENV then texio.write_nl("RTEXENV begin " .. name .. " line " .. tex.inputlineno .. " depth " .. C.env_depth .. " nest " .. tex.nest.ptr .. " cur " .. tostring(cur and cur.uid)) end
  note_runin(cur)
  if cur and cur.kind == "heading" and tex.nest.ptr == 0 then
    if iftrue("if@noskipsec") then
      -- a run-in title still pending: the environment sets it (\@trivlist's \leavevmode), so
      -- the heading's unit holds the environment, and ends with it
      cur.env_depth = C.env_depth
    else
      unit_close(); cur = nil
    end
  end
  if not cur and tex.nest.ptr == 0 then
    unit_open("env", name, true)
  end
  C.env_depth = C.env_depth + 1
end
function C.envafter(name)
  if DEBUG_ENV then texio.write_nl("RTEXENV after " .. name .. " line " .. tex.inputlineno .. " depth " .. C.env_depth .. " nest " .. tex.nest.ptr .. " cur " .. tostring(C.cur and C.cur.uid)) end
  C.env_depth = C.env_depth - 1
  if C.env_depth < 0 then C.env_depth = 0 end
  local cur = C.cur
  -- (runin: the paragraph that set the title of a run-in heading goes on into the environment)
  if C.env_depth == 0 and cur and (cur.kind == "env" or cur.kind == "par" or cur.env_depth == 0 or cur.runin)
    and tex.nest.ptr == 0 then unit_close() end
end

-- Boxes the output routine builds while a unit is open (header and footer, the two-column page
-- box, the columns of multicols) belong to the page; with the unit attribute they would be taken
-- for rows of the unit and hide the lines inside them. LuaTeX packs the page just before it runs
-- the routine, and builds the next one ("after_output") as soon as it ends, whatever \output is.
function C.output_begins()
  C.in_output = true
  tex.setattribute("global", C.attr_unit, UNSET)
  return true
end
-- back to the open unit (the attribute is global)
local function output_ends()
  C.in_output = false
  tex.setattribute("global", C.attr_unit, C.cur and C.cur.uid or UNSET)
end

-- cmd/<heading>/before hook.
function C.heading(name)
  local cur = C.cur
  -- a heading an environment produces (thebibliography's \section*{\refname}) is part of
  -- that unit
  if cur and cur.kind == "env" and C.env_depth > 0 then return end
  -- a heading right after a paragraph's last line (no blank line): the paragraph is still
  -- open and \@startsection's own \par will end it. Closing the unit now would leave the
  -- paragraph's last lines without a unit, so the heading unit opens in parafter instead.
  if cur and cur.kind == "par" and tex.nest.ptr > 0 then
    C.pending_heading = name
    return
  end
  if cur then unit_close() end
  unit_open("heading", name, true)
end

-- cmd/@afterheading/before hook: the kernel runs \@afterheading once the heading's own
-- paragraphs are typeset (\chapter and \part have two), so the heading unit ends here.
function C.afterheading()
  local cur = C.cur
  if cur and cur.kind == "heading" then unit_close() end
end

dofile(kpse.find_file("rtex-capture-linebreak.lua", "lua") or "rtex-capture-linebreak.lua")(C, params)

C.images = {}
function C.image(...) dl.note_image(C.images, ...) end

-- buildpage_filter: an insert (footnote text) is not one of its unit's rows, a live update leaves
-- it on the page: its lines lose the unit attribute while it is on the contribution list, before
-- a page can take it.
local HLIST, VLIST, INS = node.id("hlist"), node.id("vlist"), node.id("ins")
local function detach(head)
  for n in node.traverse(head) do
    if n.id == HLIST then node.set_attribute(n, C.attr_unit, UNSET)
    elseif n.id == VLIST then detach(n.head) end
  end
end
function C.build_page(event)
  if event == "after_output" then output_ends() end
  for n in node.traverse_id(INS, tex.lists.contrib_head) do detach(n.head) end
end
-- Rows of a paragraph unit that come from a deeper paragraph (nest >= 2) reached through
-- vlists only are migrated material (\vadjust, \marginpar), unless that paragraph is in a
-- display (\intertext, an equation number on a line of its own). Inside environment units
-- (floats, minipages) deeper paragraphs are the unit's own content.
local function is_insert(seq, unit)
  local p = C.paras[seq]
  if not p then return false end
  if p.groupcode == "insert" or p.groupcode == "adjust" then return true end
  local u = unit and C.units[unit]
  if u and (u.kind == "par" or u.kind == "heading") and p.nest >= 2 and not p.display then return true end
  return false
end

dofile(kpse.find_file("rtex-capture-pics.lua", "lua") or "rtex-capture-pics.lua")(C, P, json, DEBUG_ENV)

-- shipout/before: the page attributes in force for the page about to ship.
function C.page_attr(s) C.next_page_attr = s end

local function out_path(name)
  local dir = os.getenv("RTEX_CAPTURE_DIR") or os.getenv("TEXMF_OUTPUT_DIRECTORY") or "."
  return dir .. "/" .. name
end

-- A unit line found on the page being shipped: its placement, and its row within the unit.
local function place_row(unit, par, line, x, y, w, h, d)
  local u = C.units[unit]
  if not u then return 0 end
  local pl = u.placements
  local row = #pl + 1
  pl[row] = { page = C.page, row = row, x = x, y = y, w = w, h = h, d = d, par = par, line = line }
  return row
end

-- pre_shipout_filter: `b` is the page box as shipped. Its display list goes to
-- <jobname>.rtex-page<n>.bin at once (binary page list, docs/display-list.md).
function C.shipout(b)
  C.page = C.page + 1
  local attr = C.next_page_attr or ""
  C.next_page_attr = nil
  if not b then return end
  -- a /Rotate page attribute (pdflscape) turns the page in the viewer: the display list
  -- draws it unturned, so hosts take the page from the PDF
  local rot = tonumber(attr:match("/Rotate%s*(%-?%d+)") or "0") or 0
  local flags = rot % 360 ~= 0 and { page_rotate = 1, page_rotate_detail = rot } or nil
  local bytes, pics, page_height = dl.page_binary(b, C.attr_par, C.attr_line, C.page,
    { attr_unit = C.attr_unit, is_insert = is_insert, attr_pic = C.attr_pic, pic_images = C.cache_images,
      row_of = place_row, flags = flags, images = C.images })
  for _, pc in ipairs(pics) do
    local k = C.pic_keys[pc.id]
    -- one box per picture (several boxes on one baseline are joined); a picture broken over
    -- lines or pages is not recorded (never cached)
    if k and not pc.multi and not C.pics[k.key] and not C.pic_bad[k.key] then
      C.pics[k.key] = { env = k.env, page = C.page, x = pc.x, y = pc.y, w = pc.w, h = pc.h, d = pc.d,
                        page_height = page_height, state = k.state }
    elseif k and (pc.multi or C.pics[k.key]) then
      C.pics[k.key] = nil
      C.pic_bad[k.key] = true
    end
  end
  local pf = assert(io.open(out_path(string.format("%s.rtex-page%d.bin", C.jobname, C.page)), "wb"))
  pf:write(bytes)
  pf:close()
end

-- imakeidx's index commands (`makeindex -s style.ist main.idx`, `texindy ... main.idx`), one
-- per line in <jobname>.rtex-idxcmd: the session runs them between passes (the document's own
-- call would run in the source directory, where the .idx is not, and needs shell escape)
local idxcmd_started = false
function C.index_command(cmd)
  local f = io.open(out_path(C.jobname .. ".rtex-idxcmd"), idxcmd_started and "a" or "w")
  idxcmd_started = true
  if f then
    f:write((cmd:gsub("%s+", " "):gsub("^ ", ""):gsub(" $", "")), "\n")
    f:close()
  end
end

function C.finish()
  if C.cur then unit_close() end
  local paras = {}
  for seq = 1, C.seq do
    local p = C.paras[seq]
    if p then paras[#paras + 1] = p end
  end
  for _, u in ipairs(C.units) do
    u.rows = #u.placements
    u.attr_set = nil
  end
  local out = {
    version = 2, jobname = C.jobname, pages = C.page, images = C.images, pics = C.pics,
    pic_mismatch = C.pic_mismatch,
    engine = status.banner, luatex_version = status.luatex_version,
    counters = counter_names,
    paragraphs = paras, units = C.units,
  }
  local path = out_path(C.jobname .. ".rtex.json")
  local f, err = io.open(path, "w")
  if not f then error("rtex-capture: cannot write " .. path .. ": " .. tostring(err)) end
  f:write(json.encode(out, shared, true))
  f:close()
  texio.write_nl("term and log", string.format("rtex-capture: %d paragraphs, %d units, %d pages written", #paras, #C.units, C.page))
end

return C
