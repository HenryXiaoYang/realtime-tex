-- rtex-macros.lua: the meaning of a macro as text, and the definition that text stands for: the
-- capture records per unit what the document body defines, the live server defines it again
-- (shared, so both sides read and compare the same text).
local M = {}

-- \iftrue / \iffalse for a switch made by \newif (token.get_meaning has no meaning for a
-- primitive); nil otherwise
local IFTRUE, IFFALSE
local function if_meaning(name)
  local ok, t = pcall(token.create, name)
  if ok and t and t.cmdname == "relax" then return "\\relax" end
  if not ok or not t or t.cmdname ~= "if_test" then return nil end
  IFTRUE = IFTRUE or token.create("iftrue")
  IFFALSE = IFFALSE or token.create("iffalse")
  if t.mode == IFTRUE.mode then return "\\iftrue" elseif t.mode == IFFALSE.mode then return "\\iffalse" end
  return nil
end

local function get(name)
  local ok, m = pcall(token.get_meaning or token.get_macro, name)
  if not ok or not m then return nil end
  return token.get_meaning and m or "->" .. m
end

-- "#1#2->body" (no "macro:" prefix, no \long); nil when the macro is not defined.
-- \DeclareRobustCommand and a default argument keep the body in a second macro whose name (`\cs `,
-- `\\cs`) text cannot hold: those give the command that defines them,
-- "\DeclareRobustCommand[1]{body}", "\newcommand[2][{default}]{body}".
function M.meaning(name)
  local m = get(name)
  if not m then return if_meaning(name) end
  local command = "\\newcommand"
  if m == "->\\protect \\" .. name .. "  " then
    command, m = "\\DeclareRobustCommand", get(name .. " ") or ""
  end
  local inner, default = m:match("^%->\\@protected@testopt \\.-%s(\\\\.-) ({.*})$")
  if inner then m = get(inner:sub(2)) or "" elseif command == "\\newcommand" then return m end
  local params, body = m:match("^(.-)%->(.*)$")
  if not params or not token.get_meaning then return nil end
  local _, n = params:gsub("#", "")
  return command .. (n > 0 and "[" .. n .. "]" or "") .. (default and "[" .. default .. "]" or "") .. "{" .. body .. "}"
end

-- The TeX code that gives `name` the meaning `m`: \long when the current meaning is a long macro
-- or there is none (\newcommand defines long macros); nil when `m` is not a macro's meaning.
function M.definition(name, m)
  if m == "\\relax" then return "\\let\\" .. name .. "\\relax " end
  local command, args = m:match("^(\\%a+)(.*)$")
  if command == "\\newcommand" or command == "\\DeclareRobustCommand" then
    return "\\let\\" .. name .. "\\relax" .. command .. "\\" .. name .. args
  end
  local params, body = m:match("^(.-)%->(.*)$")
  if not params then return nil end
  local pre = "\\long"
  local ok, t = pcall(token.create, name)
  if ok and t and t.cmdname == "call" then pre = "" end
  return pre .. "\\def\\" .. name .. params .. "{" .. body .. "}"
end

return M
