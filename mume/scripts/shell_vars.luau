-- MUME Char/Comm provider for shell dock templates.
-- Requires room_chars.luau; load that first.
--
-- Publishes mume_char_status, mume_char_critical, and mume_app_title. Room chars and
-- group filtering live in room_chars.luau.
--
-- mume_char_critical is a space-separated list of urgent self conditions. Health and
-- position are intentionally handled separately. The current policy:
--   snared, bashed, blind, slept, wound, poison, hunger, thirst
-- Duplicate tokens are removed.

local CROSS = string.char(0xE2, 0x9A, 0x94)
local STATE_VERSION = 1

-- Durable state survives /scripts reload and /config. A fresh load seeds from cached
-- GMCP values so it can render before the next update arrives.
local state = mume_shell_vars_state
local fresh = type(state) ~= "table" or state.version ~= STATE_VERSION
if fresh then
    state = {
        version = STATE_VERSION,
        name = "",
        vitals = {},
        enabled_channels = {},
    }
    mume_shell_vars_state = state
end
state.name = type(state.name) == "string" and state.name or ""
state.vitals = type(state.vitals) == "table" and state.vitals or {}
state.enabled_channels = type(state.enabled_channels) == "table" and state.enabled_channels or {}

local vitals = state.vitals
local enabled_channels = state.enabled_channels

if fresh and type(gmcp) == "table" and type(gmcp.Char) == "table" then
    local cached_name = gmcp.Char.Name
    if type(cached_name) == "table" then
        local value = cached_name.name or cached_name.fullname
        if type(value) == "string" then
            state.name = value
        end
    end
    local cached_vitals = gmcp.Char.Vitals
    if type(cached_vitals) == "table" then
        for key, value in pairs(cached_vitals) do
            vitals[key] = value
        end
    end
end

local function merge(target, data)
    if type(data) ~= "table" then
        return
    end
    for key, value in pairs(data) do
        target[key] = value
    end
end

local function merge_vitals(data)
    if type(data) ~= "table" then
        return
    end
    for _, pair in ipairs({
        { "hp", "hp-string" },
        { "mana", "mana-string" },
        { "mp", "mp-string" },
    }) do
        if data[pair[1]] ~= nil and data[pair[2]] == nil then
            vitals[pair[2]] = nil
        end
    end
    merge(vitals, data)
end

local function enable_channel(name)
    if type(name) ~= "string" or name == "" or enabled_channels[name] then
        return
    end
    enabled_channels[name] = true
    local escaped = name:gsub("\\", "\\\\"):gsub('"', '\\"')
    send_gmcp('Comm.Channel.Enable "' .. escaped .. '"')
end

local function vital(label, description, current, maximum)
    if description ~= nil then
        return tostring(description)
    end
    if current == nil then
        return nil
    end
    if maximum ~= nil then
        return label .. " " .. tostring(current) .. "/" .. tostring(maximum)
    end
    return label .. " " .. tostring(current)
end

local function add_critical(list, seen, value)
    if value ~= nil and value ~= "" and not seen[value] then
        seen[value] = true
        table.insert(list, value)
    end
end

local function critical_status(self_char)
    local list = {}
    local seen = {}
    if self_char ~= nil then
        for _, pair in ipairs({
            { "snared", "snared" },
            { "bashed", "bashed" },
            { "blind", "blind" },
            { "slept", "slept" },
            { "wound", "wound" },
            { "poison", "poison" },
            { "hungry", "hunger" },
            { "thirsty", "thirst" },
        }) do
            if self_char[pair[1]] == true then
                add_critical(list, seen, pair[2])
            end
        end
    end
    return table.concat(list, " ")
end

local function refresh()
    local status = {}
    if vitals.mood ~= nil then
        table.insert(status, tostring(vitals.mood))
    end
    if vitals.position ~= nil then
        table.insert(status, tostring(vitals.position))
    end
    local self_char = nil
    if type(mume_room_chars_api) == "table" then
        self_char = mume_room_chars_api.self()
    end
    for _, condition in ipairs({
        "snared",
        "poison",
        "bashed",
        "blind",
        "slept",
        "wound",
        "hungry",
        "thirsty",
    }) do
        if self_char ~= nil and self_char[condition] == true then
            table.insert(status, condition)
        end
    end
    mume_char_status = table.concat(status, " ")
    mume_char_critical = critical_status(self_char)

    -- The threat title includes group members; room_chars applies filtering
    -- only to the room row.
    local attackers = {}
    if type(mume_room_chars_api) == "table" then
        attackers = mume_room_chars_api.attackers()
    end
    local threat = ""
    if #attackers > 0 then
        threat = "[" .. table.concat(attackers, ", ") .. " " .. CROSS .. "YOU] "
    end
    local title_parts = { "Halbarad - MUME" }
    if state.name ~= "" then
        title_parts[1] = title_parts[1] .. " - " .. state.name
    end
    local vital_parts = {}
    local hp = vital("HP", vitals["hp-string"], vitals.hp, vitals.maxhp)
    local mana = vital("Mana", vitals["mana-string"], vitals.mana, vitals.maxmana)
    local moves = vital("Moves", vitals["mp-string"], vitals.mp, vitals.maxmp)
    if hp ~= nil then
        table.insert(vital_parts, hp)
    end
    if mana ~= nil then
        table.insert(vital_parts, mana)
    end
    if moves ~= nil then
        table.insert(vital_parts, moves)
    end
    if #vital_parts > 0 then
        table.insert(title_parts, " [" .. table.concat(vital_parts, " ") .. "]")
    end
    mume_app_title = threat .. table.concat(title_parts, "")
end

local function clear_character()
    state.name = ""
    for key in pairs(vitals) do
        vitals[key] = nil
    end
    refresh()
end

if type(mume_room_chars_api) ~= "table" then
    error("shell_vars.luau requires room_chars.luau; load it first")
end
mume_room_chars_api.on_change = refresh

local modules = {
    "Char.Name",
    "Char.Vitals",
    "Comm.Channel",
}
if gmcp and gmcp.register then
    for _, module in ipairs(modules) do
        gmcp.register(module)
    end
end

if gmcp and gmcp.receive then
    gmcp.receive("Char.Name", function(data)
        if type(data) == "table" then
            state.name = data.name or data.fullname or state.name
        end
        refresh()
    end)
    gmcp.receive("Char.Vitals", function(data)
        merge_vitals(data)
        refresh()
    end)
    gmcp.receive("Comm.Channel.List", function(data)
        if type(data) == "table" then
            for _, channel in ipairs(data) do
                if type(channel) == "table" then
                    enable_channel(channel.name)
                end
            end
        end
    end)
    gmcp.receive("Core.Goodbye", function()
        for key in pairs(enabled_channels) do
            enabled_channels[key] = nil
        end
        clear_character()
    end)
end

if connection and connection.on_disconnect then
    connection.on_disconnect(function()
        for key in pairs(enabled_channels) do
            enabled_channels[key] = nil
        end
        clear_character()
    end)
end

refresh()
script_banner("MUME GMCP bindings")
