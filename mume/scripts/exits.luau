-- MUME exit state provider.
--
-- Tracks visible exits from Room.Info and Room.UpdateExits, plus hidden door
-- entries appended by MMapper to exits text lines:
--
--   Exits: north. - e:crystallineboulder.
--   Exits(emulated): south, {down}. - d:boulder.
--   South   - You can't distinguish a lot of details. - w:tangle.
--
-- Durable state survives /reload:
--   mume_exits_state  { version, exits = {...}, hidden = {...} }
--
-- Interface:
--   mume_exits_api.door_names()  sorted currently listed door names
--   mume_exits_api.on_change     callback fired after exit state changes
--
-- Load before completion_hints.luau.

local STATE_VERSION = 1

local state = mume_exits_state
local fresh = type(state) ~= "table" or state.version ~= STATE_VERSION
if fresh then
    state = {
        version = STATE_VERSION,
        exits = {},
        hidden = {},
    }
    mume_exits_state = state
end
state.exits = type(state.exits) == "table" and state.exits or {}
state.hidden = type(state.hidden) == "table" and state.hidden or {}

local exits = state.exits
local hidden = state.hidden

local previous = type(mume_exits_api) == "table" and mume_exits_api or nil
local api = {
    on_change = previous and previous.on_change or nil,
}
mume_exits_api = api

local function clear_map(map)
    for key in pairs(map) do
        map[key] = nil
    end
end

local function replace_exits(data)
    clear_map(exits)
    clear_map(hidden)
    if type(data) ~= "table" then
        return
    end
    for direction, exit in pairs(data) do
        if type(direction) == "string" and direction ~= "" and exit ~= false and exit ~= nil then
            exits[direction] = exit
        end
    end
end

local function update_exits(data)
    if type(data) ~= "table" then
        return
    end
    for direction, exit in pairs(data) do
        if type(direction) == "string" and direction ~= "" then
            if exit == false then
                exits[direction] = nil
                hidden[direction] = nil
            else
                exits[direction] = exit
            end
        end
    end
end

if fresh and type(gmcp) == "table" and type(gmcp.Room) == "table" then
    local info = gmcp.Room.Info
    if type(info) == "table" and type(info.exits) == "table" then
        replace_exits(info.exits)
    end
end

local function sorted_keys(map)
    local keys = {}
    for key in pairs(map) do
        if type(key) == "string" and key ~= "" then
            table.insert(keys, key)
        end
    end
    table.sort(keys)
    return keys
end

local function add_name(names, seen, name)
    if type(name) ~= "string" or name == "" then
        return
    end
    local key = string.lower(name)
    if not seen[key] then
        seen[key] = true
        table.insert(names, name)
    end
end

api.door_names = function()
    local names = {}
    local seen = {}
    for _, direction in ipairs(sorted_keys(exits)) do
        local exit = exits[direction]
        if type(exit) == "table" then
            add_name(names, seen, exit.name)
        end
    end
    for _, direction in ipairs(sorted_keys(hidden)) do
        local exit = hidden[direction]
        if type(exit) == "table" then
            add_name(names, seen, exit.name)
        end
    end
    table.sort(names)
    return names
end

local function notify()
    if type(api.on_change) == "function" then
        api.on_change()
    end
end

if gmcp and gmcp.on_ready then
    gmcp.on_ready(function()
        gmcp.register("Room.Info")
        gmcp.register("Room.UpdateExits")
    end)
end

if gmcp and gmcp.receive then
    gmcp.receive("Room.Info", function(data)
        if type(data) == "table" then
            replace_exits(data.exits)
        else
            replace_exits(nil)
        end
        notify()
    end)
    gmcp.receive("Room.UpdateExits", function(data)
        update_exits(data)
        notify()
    end)
end

local function last_separator(line)
    local last = nil
    local init = 1
    while true do
        local position = line:find(" - ", init, true)
        if position == nil then
            break
        end
        last = position
        init = position + 3
    end
    return last
end

local function parse_hidden_entry(token)
    local direction, rest = token:match("^([neswud]):(.+)$")
    if direction == nil then
        return nil
    end
    local name = rest
    local open = rest:find("(", 1, true)
    local flags = {}
    if open ~= nil then
        if rest:sub(-1) ~= ")" then
            return nil
        end
        name = rest:sub(1, open - 1)
        local flag_text = rest:sub(open + 1, #rest - 1)
        if flag_text == "" then
            return nil
        end
        for flag in flag_text:gmatch("[^,]+") do
            if not flag:match("^[a-z]+$") then
                return nil
            end
            table.insert(flags, flag)
        end
    end
    if name ~= "" and not name:match("^[A-Za-z0-9_-]+$") then
        return nil
    end
    return {
        direction = direction,
        name = name ~= "" and name or nil,
        flags = flags,
    }
end

local function parse_hidden_suffix(line)
    if line:sub(-1) ~= "." then
        return nil
    end
    local separator = last_separator(line)
    if separator == nil then
        return nil
    end
    local body = line:sub(separator + 3, #line - 1)
    local entries = {}
    for token in body:gmatch("%S+") do
        local entry = parse_hidden_entry(token)
        if entry == nil then
            return nil
        end
        table.insert(entries, entry)
    end
    if #entries == 0 then
        return nil
    end
    return entries
end

local function replace_hidden(entries)
    clear_map(hidden)
    if entries == nil then
        return
    end
    for _, entry in ipairs(entries) do
        hidden[entry.direction] = {
            name = entry.name,
            flags = entry.flags,
        }
    end
end

local function is_exits_line(line)
    return line:find("Exits:", 1, true) ~= nil
        or line:find("Exits(emulated):", 1, true) ~= nil
end

local function handle_exit_line(line)
    local entries = parse_hidden_suffix(line)
    if entries ~= nil then
        replace_hidden(entries)
        notify()
        return
    end
    if is_exits_line(line) and next(hidden) ~= nil then
        replace_hidden(nil)
        notify()
    end
end

trigger_literal("", function(_, line, out)
    if out:is_prompt() then
        return
    end
    handle_exit_line(line)
end)

script_banner("MUME room exit state")
