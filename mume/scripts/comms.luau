-- MUME GMCP communication log and tell/narrate browser.
--
-- Load with: /scripts load mume/scripts/comms.luau
--
-- Records every Comm.Channel.Text event in durable state (mume_comms_state),
-- with views for player tells, group tells, and narrates. Retention is
-- unbounded: messages are never evicted until a fresh VM resets state.
--
-- Commands:
--   tells [player|group] [count]
--   narrates [count]
--
-- Count defaults to 10. Durable state survives /scripts reload within a session;
-- a fresh VM resets it.

local STATE_VERSION = 1
local DEFAULT_LIMIT = 10
local ESC = string.char(27)

local state = mume_comms_state
if type(state) ~= "table" or state.version ~= STATE_VERSION then
    state = {
        version = STATE_VERSION,
        messages = {},
        channels = {},
    }
    mume_comms_state = state
end
state.messages = type(state.messages) == "table" and state.messages or {}
state.channels = type(state.channels) == "table" and state.channels or {}

local function lower(value)
    if type(value) ~= "string" then
        return ""
    end
    return string.lower(value)
end

local function starts_with(value, prefix)
    return value:sub(1, #prefix) == prefix
end

local function strip_ansi(text)
    if type(text) ~= "string" then
        return ""
    end
    return (text:gsub(ESC .. "%[[0-9;?]*[%a]", ""))
end

local function plain_lower(text)
    local plain = string.lower(strip_ansi(text))
    return (plain:gsub("^%s+", ""))
end

local function replace_channels(data)
    if type(data) ~= "table" then
        return
    end
    local next_channels = {}
    for _, entry in ipairs(data) do
        if type(entry) == "table" and type(entry.name) == "string" and entry.name ~= "" then
            next_channels[string.lower(entry.name)] = {
                name = entry.name,
                caption = type(entry.caption) == "string" and entry.caption or "",
                command = type(entry.command) == "string" and entry.command or "",
            }
        end
    end
    state.channels = next_channels
end

if type(gmcp) == "table"
    and type(gmcp.Comm) == "table"
    and type(gmcp.Comm.Channel) == "table"
    and type(gmcp.Comm.Channel.List) == "table"
then
    replace_channels(gmcp.Comm.Channel.List)
end

local function channel_meta(message)
    return state.channels[message.channel]
end

local function is_tell_channel(message)
    local channel = message.channel
    if channel == "tells" or channel == "tell" then
        return true
    end
    local meta = channel_meta(message)
    if meta ~= nil then
        return lower(meta.command) == "tell" or lower(meta.caption) == "tells"
    end
    return false
end

local function is_group_tell(message)
    local channel = message.channel
    if channel == "group" or channel == "groups" or channel == "gtell" or channel == "gtells" then
        return true
    end
    if lower(message.destination) == "group" then
        return true
    end
    local meta = channel_meta(message)
    if meta ~= nil then
        local command = lower(meta.command)
        local caption = lower(meta.caption)
        if command == "group" or command == "gtell" or caption == "group" or caption == "group tells" then
            return true
        end
    end
    if is_tell_channel(message) then
        local plain = plain_lower(message.text)
        local talker = lower(message.talker)
        if talker == "you" then
            return starts_with(plain, "you tell the group")
                or starts_with(plain, "you tell your group")
                or starts_with(plain, "you tell the party")
        end
        if talker ~= "" then
            return starts_with(plain, talker .. " tells the group")
                or starts_with(plain, talker .. " tells your group")
                or starts_with(plain, talker .. " tells the party")
        end
    end
    return false
end

local function is_npc_tell(message)
    return lower(message.talker_type) == "npc"
end

local function is_player_tell(message)
    return is_tell_channel(message) and not is_group_tell(message) and not is_npc_tell(message)
end

local function is_narrates_channel(message)
    local channel = message.channel
    if channel == "tales" or channel == "narrate" or channel == "narrates" then
        return true
    end
    local meta = channel_meta(message)
    if meta ~= nil then
        local command = lower(meta.command)
        local caption = lower(meta.caption)
        return command == "narrate"
            or command == "narrates"
            or caption == "tales"
            or caption == "narrate"
            or caption == "narrates"
    end
    return false
end

local function other_player(message)
    local talker = message.talker
    if lower(talker) == "you" then
        local destination = message.destination
        if type(destination) == "string" and destination ~= "" and lower(destination) ~= "group" then
            return destination
        end
        return nil
    end
    if type(talker) == "string" and talker ~= "" then
        return talker
    end
    return nil
end

local function save_message(data)
    if type(data) ~= "table" then
        return
    end
    local channel = lower(data.channel)
    if channel == "" then
        channel = "unknown"
    end
    local message = {
        channel = channel,
        talker = type(data.talker) == "string" and data.talker or "",
        text = type(data.text) == "string" and data.text or "",
    }
    if type(data.destination) == "string" and data.destination ~= "" then
        message.destination = data.destination
    end
    if type(data["talker-type"]) == "string" and data["talker-type"] ~= "" then
        message.talker_type = data["talker-type"]
    end
    table.insert(state.messages, message)
end

local function format_message(message)
    if lower(message.talker) ~= "you" then
        return message.text
    end
    if is_group_tell(message) then
        return "You tell the group: " .. message.text
    end
    if is_player_tell(message) then
        local destination = message.destination
        if type(destination) == "string" and destination ~= "" then
            return "You tell " .. destination .. ": " .. message.text
        end
        return "You tell: " .. message.text
    end
    if is_narrates_channel(message) then
        return "You narrate: " .. message.text
    end
    return message.text
end

local function collect_messages(predicate)
    local result = {}
    for _, message in ipairs(state.messages) do
        if predicate(message) then
            table.insert(result, message)
        end
    end
    return result
end

local function recent_window(list, count)
    local total = #list
    local shown = math.min(count, total)
    local start = total - shown + 1
    local result = {}
    for index = start, total do
        table.insert(result, list[index])
    end
    return result, shown, total
end

local function sorted_tell_players()
    local players = {}
    for index, message in ipairs(state.messages) do
        if is_player_tell(message) then
            local name = other_player(message)
            if name ~= nil and name ~= "" then
                local key = string.lower(name)
                local entry = players[key]
                if entry == nil then
                    entry = { key = key, name = name, count = 0, last_index = index }
                    players[key] = entry
                end
                entry.name = name
                entry.count = entry.count + 1
                entry.last_index = index
            end
        end
    end
    local list = {}
    for _, entry in pairs(players) do
        table.insert(list, entry)
    end
    table.sort(list, function(a, b)
        if a.last_index ~= b.last_index then
            return a.last_index > b.last_index
        end
        return a.key < b.key
    end)
    return list
end

local function print_tells_players(count)
    local players = sorted_tell_players()
    if #players == 0 then
        print("No tells recorded.\n")
        print("\n")
        return
    end
    local shown = math.min(count, #players)
    if #players > shown then
        print(string.format("Tell conversations (showing %d of %d):\n", shown, #players))
    else
        print(string.format("Tell conversations (%d):\n", #players))
    end
    for index = 1, shown do
        local player = players[index]
        local noun = player.count == 1 and "tell" or "tells"
        print(string.format("%2d. %s (%d %s)\n", index, player.name, player.count, noun))
    end
    print("\n")
end

local function print_tells_player(name, count)
    local key = string.lower(name)
    local list = collect_messages(function(message)
        if not is_player_tell(message) then
            return false
        end
        local other = other_player(message)
        return other ~= nil and string.lower(other) == key
    end)
    if #list == 0 then
        print("No tells with " .. name .. " recorded.\n")
        print("\n")
        return
    end
    local display = other_player(list[#list]) or name
    local window, shown, total = recent_window(list, count)
    if total > shown then
        print(string.format("Tells with %s (showing last %d of %d):\n", display, shown, total))
    else
        print(string.format("Tells with %s (%d):\n", display, total))
    end
    for _, message in ipairs(window) do
        print(format_message(message) .. "\n")
    end
    print("\n")
end

local function print_message_list(title, list, count, empty_text)
    if #list == 0 then
        print(empty_text .. "\n")
        print("\n")
        return
    end
    local window, shown, total = recent_window(list, count)
    if total > shown then
        print(string.format("%s (showing last %d of %d):\n", title, shown, total))
    else
        print(string.format("%s (%d):\n", title, total))
    end
    for _, message in ipairs(window) do
        print(format_message(message) .. "\n")
    end
    print("\n")
end

local function print_group_tells(count)
    print_message_list("Group tells", collect_messages(is_group_tell), count, "No group tells recorded.")
end

local function print_narrates(count)
    print_message_list("Narrates", collect_messages(is_narrates_channel), count, "No narrates recorded.")
end

local function parse_limit(token)
    local number = tonumber(token)
    if number == nil then
        return nil, false
    end
    if number < 1 or number % 1 ~= 0 then
        return nil, true
    end
    return number, true
end

alias_literal("tells", function(matches)
    local count = DEFAULT_LIMIT
    local target = nil
    local has_count = false
    for _, token in ipairs(matches) do
        local value, numeric = parse_limit(token)
        if numeric then
            if value == nil or has_count then
                print("usage: tells [player|group] [count]\n")
                return
            end
            count = value
            has_count = true
        else
            if target ~= nil then
                print("usage: tells [player|group] [count]\n")
                return
            end
            target = token
        end
    end
    if target == nil then
        print_tells_players(count)
    elseif string.lower(target) == "group" then
        print_group_tells(count)
    else
        print_tells_player(target, count)
    end
end)

alias_literal("narrates", function(matches)
    local count = DEFAULT_LIMIT
    if #matches > 1 then
        print("usage: narrates [count]\n")
        return
    end
    if matches[1] ~= nil then
        local value, numeric = parse_limit(matches[1])
        if not numeric or value == nil then
            print("usage: narrates [count]\n")
            return
        end
        count = value
    end
    print_narrates(count)
end)

if gmcp and gmcp.receive then
    gmcp.receive("Comm.Channel.List", function(data)
        replace_channels(data)
    end)
    gmcp.receive("Comm.Channel.Text", function(data)
        save_message(data)
    end)
end

if gmcp and gmcp.register then
    gmcp.register("Comm.Channel")
end

script_banner("tells [player|group] [count]; narrates [count]")
