-- MUME completion hints from room exit state.
--
-- Tracks visible exits from Room.Info and Room.UpdateExits and publishes one
-- completion hint per currently listed exit door name. Exits without a door
-- name are ignored. Durable state survives /reload and is republished at load
-- time.

local STATE_VERSION = 1
local DOOR_COMMANDS = {
    "o",
    "op",
    "ope",
    "open",
    "c",
    "cl",
    "clo",
    "clos",
    "close",
    "p",
    "pi",
    "pic",
    "pick",
    "un",
    "unl",
    "unlo",
    "unloc",
    "unlock",
}

local state = mume_completion_hints_state
local fresh = type(state) ~= "table" or state.version ~= STATE_VERSION
if fresh then
    state = {
        version = STATE_VERSION,
        exits = {},
    }
    mume_completion_hints_state = state
end
state.exits = type(state.exits) == "table" and state.exits or {}

local exits = state.exits

local function clear_map(map)
    for key in pairs(map) do
        map[key] = nil
    end
end

local function replace_exits(data)
    clear_map(exits)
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

local function door_names()
    local names = {}
    for _, exit in pairs(exits) do
        if type(exit) == "table" and type(exit.name) == "string" and exit.name ~= "" then
            table.insert(names, exit.name)
        end
    end
    table.sort(names)
    return names
end

local function publish()
    local hints = {}
    for _, name in ipairs(door_names()) do
        table.insert(hints, { text = name, commands = DOOR_COMMANDS })
    end
    if completions and completions.replace_hints then
        completions.replace_hints(hints)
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
        publish()
    end)
    gmcp.receive("Room.UpdateExits", function(data)
        update_exits(data)
        publish()
    end)
end

publish()
script_banner("room door completion hints")
