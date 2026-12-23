-- rtex-serve-rescue.lua: for rtex-serve.lua, ending a unit whose errors would end the server. A
-- half-typed command takes what follows it for its argument: in \frac\end{equation} the \end, so
-- that groups are still open when the unit's closing tokens run, or those never run. TeX then
-- goes on with the wrong tokens, and stops for good after 100 errors in a row: LaTeX's \end
-- repeats one while it is given a command for a name, and LuaTeX's own \right. for a \left
-- without one closes nothing.
--
-- Every request ends with \rtex@guard, which calls S.rescue. It is \outer: no macro takes it for
-- its argument and no \if skips it. A unit with MAX_ERRORS errors is given up: what TeX has still
-- to read of it is dropped, up to the guard. S.rescue then closes what is open, one group or
-- conditional a call, and has the closing tokens run again, so that the unit gets its result, an
-- error, and the server is ready for the next.
--
-- Returns a function that takes the server table S and the number of the \luafunction slot to
-- use, and returns the definition of \rtex@guard.
local MAX_ERRORS = 50

local get_next, put_next, create = token.get_next, token.put_next, token.create
local CHARS = { ["{"] = 1, ["}"] = 2, ["$"] = 3, ["."] = 12 }
-- Puts tokens (names of control sequences, or CHARS) before what TeX reads next. As a list: every
-- tex.print is an open file until TeX has read past it, and TeX allows 15.
local function put(names)
  local t = {}
  for i, n in ipairs(names) do t[i] = CHARS[n] and create(n:byte(), CHARS[n]) or create(n) end
  put_next(t)
end

-- The next token, also when it is the guard.
local function next_token()
  tex.suppressoutererror = 1
  local t = get_next()
  tex.suppressoutererror = 0
  return t
end

-- Drops what is left of the unit, but stops at a token TeX has to find: the end of a \write, or
-- of the template of an alignment cell (kept for S.rescue: nothing else ends the cell).
local function drop_input(cur)
  local braces, t = 0, next_token()
  while t.csname ~= "rtex@guard" and t.csname ~= "endtemplate" and t.csname ~= "endwrite" do
    if not t.csname then braces = braces + (t.command == 1 and 1 or t.command == 2 and -1 or 0) end
    t = next_token()
  end
  if t.csname == "endwrite" then put_next(create(125, 2), t); return end
  if t.csname == "endtemplate" then cur.endtemplate = t else cur.braces = (cur.braces or 0) + braces end
  put{ "rtex@guard" }
end

-- What closes a group, by tex.currentgrouptype: \begingroup, $, \left; a brace the others.
local CLOSERS = { [14] = { "endgroup" }, [15] = { "$" }, [16] = { "right", "." } }
local ALIGN = 6

return function(S, slot)
  -- after each error (rtex-serve.lua, S.on_error)
  function S.limit_errors()
    if S.current and #S.errors >= MAX_ERRORS and #S.errors % 10 == 0 then drop_input(S.current) end
  end

  function S.rescue()
    local cur = S.current
    if not cur then return end
    local level, kind, ifs = tex.currentgrouplevel, tex.currentgrouptype, tex.currentiflevel
    cur.rescues = (cur.rescues or 0) + 1
    if ifs <= cur.iflevel and level == 0 or cur.rescues > 1000 then
      if #S.errors == 0 then S.errors[1] = { message = "Incomplete input" } end
      cur.rescued = true
      -- \par: text after an end that closed the unit's own box (\and) started a paragraph out here
      tex.sprint(S.cct, "\\par\\rtex@resetstate " .. S.tail(cur.ctx))
      return
    end
    local braces, close = cur.braces or 0, { "}" }
    cur.braces = 0
    if ifs > cur.iflevel then
      close = { "fi" }
    elseif kind == ALIGN and cur.endtemplate then
      put_next(cur.endtemplate)
      cur.endtemplate = nil
      return
    elseif kind == ALIGN then
      -- \cr only ends a cell when the braces read in it balance, to within the two TeX makes up
      -- for, and nothing tells by how many they do not: try 0, 5, -5, 10, -10 more
      cur.crs = cur.cr_level == level and cur.crs + 1 or 0
      cur.cr_level = level
      braces = braces + (cur.crs % 2 == 0 and 5 or -5) * cur.crs
      close = { "cr", "egroup" }
    else
      close = CLOSERS[kind] or close
    end
    put{ "rtex@guard" }
    put(close)
    -- the last call closed nothing: TeX is reading a text (\edef, \write), which ends first
    local state = level .. " " .. kind .. " " .. ifs
    if cur.state == state and kind ~= ALIGN then put{ "}" } end
    cur.state = state
    if braces ~= 0 then
      -- \iffalse}\fi: the braces count, and do nothing else
      put{ "fi" }
      for _ = 1, math.abs(braces) do put{ braces > 0 and "}" or "{" } end
      put{ "iffalse" }
    end
  end

  -- The guard ends with itself, for an \if that takes its first tokens to compare; the function
  -- takes that one away.
  lua.get_functions_table()[slot] = function() next_token(); S.rescue() end
  return "\\outer\\def\\rtex@guard{\\relax\\luafunction" .. slot .. " \\rtex@guard}"
end
