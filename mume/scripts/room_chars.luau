-- MUME Room.Chars provider for shell dock templates.
-- Load before shell_vars.luau.
--
-- Publishes:
--   mume_room_chars      rendered room row
--   mume_room_chars_api  attackers(), self(), on_change
--
-- Room-character policy
-- ---------------------
-- State:
--   Room.Chars.Set    replaces the set; an empty array clears it
--   Room.Chars.Add    inserts one character or an array
--   Room.Chars.Update merges fields; absent fields keep their old values
--   Room.Chars.Remove removes by numeric id
--   Group.* follows the same Set/Add/Update/Remove rules.
--
-- Group filtering:
--   Group.id and Room.Chars.id are different namespaces and collide in live
--   MUME traffic (for example Group id 2 can be a pack horse while Room.Chars
--   id 2 is a Beorning man). Never join the two modules by id.
--   Primary join: Group.label matches Room.Chars.labels.
--   Fallback: exact name match, only when Group.mapid == Room.Info.id.
--   A room character is hidden only when it has at least one label and is
--   identified as a group member. Unlabelled characters always remain.
--
-- Markers:
--   TARGET prefix  flags contains "opponent" (current target)
--   H suffix       flags contains "hidden"
--   FIGHTING YOU   fighting == "you"
--   FIGHTING Name  fighting another character; resolve Room.Chars ids/names only
--
-- Folding and order:
--   Exact labels, including markers, fold as "Nx label".
--   Categories, checked in this order:
--     0 target
--     1 fighting you
--     2 type == "enemy"
--     3 other fighting
--     4 type == "ally"
--     5 remaining
--   An enemy fighting you is category 1; an ally fighting someone else is
--   category 3. Within a category, exact-label groups sort by the lowest
--   first-seen Room.Chars id. No label tie-break is used.
--
-- The threat title uses every room character (including group members) whose
-- fighting == "you"; group filtering applies only to mume_room_chars.

local TARGET = string.char(0xF3, 0xB0, 0x93, 0xBE)
local FIGHTING = string.char(0xF3, 0xB0, 0x9E, 0x87)

local previous = type(mume_room_chars_api) == "table" and mume_room_chars_api or nil
local api = {
    on_change = previous and previous.on_change or nil,
}
mume_room_chars_api = api

local STATE_VERSION = 1
local state = mume_room_chars_state
local fresh = type(state) ~= "table" or state.version ~= STATE_VERSION
if fresh then
    state = {
        version = STATE_VERSION,
        chars = {},
        group = {},
        room_id = nil,
    }
    mume_room_chars_state = state
end
state.chars = type(state.chars) == "table" and state.chars or {}
state.group = type(state.group) == "table" and state.group or {}

local chars = state.chars
local group = state.group

local function clear_map(map)
    for key in pairs(map) do
        map[key] = nil
    end
end

-- Apply one Set/Add/Update/Remove payload. Set replaces (including an empty
-- table); Add inserts; Update merges; a numeric payload removes.
local function set_map(map, data, replace)
    if type(data) == "number" then
        map[tostring(data)] = nil
        return
    end
    if type(data) ~= "table" then
        return
    end
    if data[1] ~= nil then
        if replace then
            clear_map(map)
        end
        for _, value in ipairs(data) do
            if value.id ~= nil then
                map[tostring(value.id)] = value
            end
        end
        return
    end
    if replace then
        clear_map(map)
    end
    if data.id ~= nil then
        local id = tostring(data.id)
        map[id] = map[id] or {}
        for key, value in pairs(data) do
            if key ~= "id" then
                map[id][key] = value
            end
        end
    end
end

if fresh and type(gmcp) == "table" then
    if type(gmcp.Room) == "table" then
        local info = gmcp.Room.Info
        if type(info) == "table" and info.id ~= nil then
            state.room_id = info.id
        end
        local room_chars = gmcp.Room.Chars
        if type(room_chars) == "table" and type(room_chars.Set) == "table" then
            set_map(chars, room_chars.Set, true)
        end
    end
    local group_gmcp = gmcp.Group
    if type(group_gmcp) == "table" and type(group_gmcp.Set) == "table" then
        set_map(group, group_gmcp.Set, true)
    end
end

local function flag(character, name)
    if type(character.flags) ~= "table" then
        return false
    end
    for _, value in ipairs(character.flags) do
        if value == name then
            return true
        end
    end
    return false
end

-- Group ids are not Room.Chars ids. Build the two structured identities we
-- can compare: labels always, names only for the current room.
local function group_identities()
    local labels = {}
    local names = {}
    for _, character in pairs(group) do
        if type(character.label) == "string" and character.label ~= "" then
            labels[character.label] = true
        end
        if type(character.name) == "string"
            and character.name ~= ""
            and state.room_id ~= nil
            and character.mapid == state.room_id
        then
            names[character.name] = true
        end
    end
    return labels, names
end

-- Only labelled room characters can be confidently joined to Group.
local function has_labels(character)
    return type(character.labels) == "table" and next(character.labels) ~= nil
end

-- Label match is the primary join; exact name is the same-room fallback.
local function is_group_member(character, labels, names)
    if type(character.labels) == "table" then
        for _, label in ipairs(character.labels) do
            if labels[label] then
                return true
            end
        end
    end
    return type(character.name) == "string" and names[character.name] == true
end

-- exclude_group drops only labelled group members. Unlabelled characters are
-- always kept, even when their name matches a group member.
local function sorted_chars(exclude_group)
    local labels, names = nil, nil
    if exclude_group then
        labels, names = group_identities()
    end
    local list = {}
    for id, character in pairs(chars) do
        if labels == nil
            or not has_labels(character)
            or not is_group_member(character, labels, names)
        then
            table.insert(list, { id = tonumber(id) or 0, character = character })
        end
    end
    table.sort(list, function(a, b)
        return a.id < b.id
    end)
    return list
end

-- Resolve a Room.Chars.fighting value. Group ids are intentionally not used
-- because they are a separate namespace and can point at a different character.
local function fighting_name(value)
    if value == nil or value == "you" then
        return nil
    end
    local key = tostring(value)
    local character = chars[key]
    if character ~= nil and type(character.name) == "string" and character.name ~= "" then
        return character.name
    end
    if type(value) == "string" then
        return value
    end
    if type(value) == "number" then
        return tostring(value)
    end
    return nil
end

-- Build one rendered label and its category. Target wins over fighting, and
-- fighting-you wins over enemy type.
local function room_char_label(character)
    local label = character.name
    if type(label) ~= "string" or label == "" then
        return nil
    end
    if flag(character, "opponent") then
        label = TARGET .. label
    end
    local marks = {}
    if flag(character, "hidden") then
        table.insert(marks, "H")
    end
    if character.fighting == "you" then
        table.insert(marks, FIGHTING .. "YOU")
    elseif character.fighting ~= nil then
        local opponent = fighting_name(character.fighting)
        if opponent ~= nil then
            table.insert(marks, FIGHTING .. opponent)
        end
    end
    if #marks > 0 then
        label = label .. " " .. table.concat(marks, " ")
    end
    local order = 5
    if flag(character, "opponent") then
        order = 0
    elseif character.fighting == "you" then
        order = 1
    elseif character.type == "enemy" then
        order = 2
    elseif character.fighting ~= nil then
        order = 3
    elseif character.type == "ally" then
        order = 4
    end
    return { label = label, order = order }
end

local function notify()
    if type(api.on_change) == "function" then
        api.on_change()
    end
end

local function refresh_room_chars()
    -- Fold exact labels first, then sort groups by category and first id.
    local folded = {}
    local order = {}
    for _, entry in ipairs(sorted_chars(true)) do
        local label = room_char_label(entry.character)
        if label ~= nil then
            local group_entry = folded[label.label]
            if group_entry == nil then
                group_entry = {
                    label = label.label,
                    order = label.order,
                    count = 0,
                    id = entry.id,
                }
                folded[label.label] = group_entry
                table.insert(order, group_entry)
            end
            group_entry.count = group_entry.count + 1
        end
    end
    table.sort(order, function(a, b)
        if a.order ~= b.order then
            return a.order < b.order
        end
        return a.id < b.id
    end)
    local labels = {}
    for _, entry in ipairs(order) do
        if entry.count > 1 then
            table.insert(labels, tostring(entry.count) .. "x " .. entry.label)
        else
            table.insert(labels, entry.label)
        end
    end
    mume_room_chars = table.concat(labels, ", ")
    notify()
end

local function reset_room_state()
    clear_map(chars)
    clear_map(group)
    state.room_id = nil
    refresh_room_chars()
end

api.attackers = function()
    local attackers = {}
    for _, entry in ipairs(sorted_chars()) do
        local character = entry.character
        if character.fighting == "you" and type(character.name) == "string" then
            table.insert(attackers, character.name)
        end
    end
    return attackers
end

api.self = function()
    for _, character in pairs(group) do
        if character.type == "you" then
            return character
        end
    end
    return nil
end

local modules = {
    "Room.Info",
    "Room.Chars",
    "Group",
}
if gmcp and gmcp.register then
    for _, module in ipairs(modules) do
        gmcp.register(module)
    end
end

if gmcp and gmcp.receive then
    gmcp.receive("Room.Info", function(data)
        if type(data) == "table" then
            state.room_id = data.id
        end
        refresh_room_chars()
    end)
    for _, module in ipairs({
        "Room.Chars.Set",
        "Room.Chars.Add",
        "Room.Chars.Update",
        "Room.Chars.Remove",
    }) do
        local replace = module == "Room.Chars.Set"
        gmcp.receive(module, function(data)
            set_map(chars, data, replace)
            refresh_room_chars()
        end)
    end
    for _, module in ipairs({
        "Group.Set",
        "Group.Add",
        "Group.Update",
        "Group.Remove",
    }) do
        local replace = module == "Group.Set"
        gmcp.receive(module, function(data)
            set_map(group, data, replace)
            refresh_room_chars()
        end)
    end
    gmcp.receive("Core.Goodbye", reset_room_state)
end

if connection and connection.on_disconnect then
    connection.on_disconnect(reset_room_state)
end

refresh_room_chars()
script_banner("Room character labels")
