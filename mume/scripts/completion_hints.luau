-- MUME completion hints from room exit door names.
--
-- Requires exits.luau; load it first. Subscribes to mume_exits_api.on_change
-- and publishes one hint per currently listed door name, scoped to the
-- accepted door-action command prefixes.

if type(mume_exits_api) ~= "table" then
    error("completion_hints.luau requires exits.luau; load it first")
end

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

local function publish()
    local hints = {}
    for _, name in ipairs(mume_exits_api.door_names()) do
        table.insert(hints, { text = name, commands = DOOR_COMMANDS })
    end
    if completions and completions.replace_hints then
        completions.replace_hints(hints)
    end
end

mume_exits_api.on_change = publish
publish()
script_banner("room door completion hints")
