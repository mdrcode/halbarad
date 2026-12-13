-- MUME GMCP provider for [shell.bindings].
-- Load after /config mume_dev/mume.toml.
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
local CROSS = string.char(0xE2, 0x9A, 0x94)

local name = ""
local vitals = {}
local room = {}
local chars = {}
local group = {}
local enabled_channels = {}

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

local function enable_channel(name)
    if type(name) ~= "string" or name == "" or enabled_channels[name] then
        return
    end
    enabled_channels[name] = true
    local escaped = name:gsub("\\", "\\\\"):gsub('"', '\\"')
    send_gmcp('Comm.Channel.Enable "' .. escaped .. '"')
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
            and room.id ~= nil
            and character.mapid == room.id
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

local function refresh()
    local status = {}
    if vitals.mood ~= nil then
        table.insert(status, tostring(vitals.mood))
    end
    if vitals.position ~= nil then
        table.insert(status, tostring(vitals.position))
    end
    local self_char = nil
    for _, character in pairs(group) do
        if character.type == "you" then
            self_char = character
        end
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

    -- Fold exact labels first, then sort groups by category and first id.
    local room_groups = {}
    local room_order = {}
    for _, entry in ipairs(sorted_chars(true)) do
        local label = room_char_label(entry.character)
        if label ~= nil then
            local group = room_groups[label.label]
            if group == nil then
                group = { label = label.label, order = label.order, count = 0, id = entry.id }
                room_groups[label.label] = group
                table.insert(room_order, group)
            end
            group.count = group.count + 1
        end
    end
    table.sort(room_order, function(a, b)
        if a.order ~= b.order then
            return a.order < b.order
        end
        return a.id < b.id
    end)
    local labels = {}
    for _, entry in ipairs(room_order) do
        if entry.count > 1 then
            table.insert(labels, tostring(entry.count) .. "x " .. entry.label)
        else
            table.insert(labels, entry.label)
        end
    end
    mume_room_chars = #labels > 0 and ("room: " .. table.concat(labels, ", ")) or ""

    -- The threat title intentionally includes group members; only the room row
    -- applies group filtering.
    local attackers = {}
    for _, entry in ipairs(sorted_chars()) do
        local character = entry.character
        if character.fighting == "you" and type(character.name) == "string" then
            table.insert(attackers, character.name)
        end
    end
    local threat = ""
    if #attackers > 0 then
        threat = "[" .. table.concat(attackers, ", ") .. " " .. CROSS .. "YOU] "
    end
    local title_parts = { "Halbarad - MUME" }
    if name ~= "" then
        title_parts[1] = title_parts[1] .. " - " .. name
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

local modules = {
    "Char.Name",
    "Char.Vitals",
    "Room.Info",
    "Room.Chars",
    "Group",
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
            name = data.name or data.fullname or name
        end
        refresh()
    end)
    gmcp.receive("Char.Vitals", function(data)
        merge_vitals(data)
        refresh()
    end)
    gmcp.receive("Room.Info", function(data)
        merge(room, data)
        refresh()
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
            refresh()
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
            refresh()
        end)
    end
    gmcp.receive("Comm.Channel.List", function(data)
        if type(data) == "table" then
            for _, channel in ipairs(data) do
                if type(channel) == "table" then
                    enable_channel(channel.name)
                end
            end
        end
    end)
end

refresh()
script_banner("MUME GMCP bindings")
