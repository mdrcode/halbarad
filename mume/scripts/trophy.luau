-- Attribute XP gained from a kill to the kill line.
--
-- MUME reports XP through Char.Vitals.xp. Kill text arrives as:
--   You receive your share of experience.   (mob)
--   You feel more experienced.              (player)
-- followed within five lines by a death line. The XP delta since the last
-- checkpoint belongs to the first recognized kill; later kills on the same
-- heartbeat see a zero delta and show "?".
--
-- This mirrors MMapper's AdventureTracker/KillAndXPParser:
--   https://github.com/MUME/MMapper/tree/master/src/adventure
--
-- Level-ups, achievements, completed tasks, and death also consume the
-- current XP delta so unrelated XP does not leak onto the next kill. The
-- checkpoint survives reconnects and resets only when the character changes.
-- `kills [count]` lists the most recent kills; count defaults to 10.
-- Durable state lives in `mume_trophy` so it also survives /scripts reload
-- and /config; only the transient kill-sequence parser state resets.

local SHARE_MOB = "You receive your share of experience."
local SHARE_PLAYER = "You feel more experienced."
local LEVEL = "You gain a level!"
local ACHIEVEMENT = "You achieved something new!"
local TASK = "With the task complete, you feel more"
local DIED = "You are dead! Sorry..."
local MAX_KILLS = 100
local DEFAULT_KILLS = 10
local STATE_VERSION = 1

-- Durable state survives /scripts reload and /config. Transient parser state does not.
local state = mume_trophy
local fresh = type(state) ~= "table" or state.version ~= STATE_VERSION
if fresh then
    state = {
        version = STATE_VERSION,
        char_name = nil,
        current_xp = nil,
        last_xp = nil,
        recent_kills = {},
    }
    mume_trophy = state
end
state.recent_kills = type(state.recent_kills) == "table" and state.recent_kills or {}

if fresh and type(gmcp) == "table" and type(gmcp.Char) == "table" then
    local name = gmcp.Char.Name
    if type(name) == "table" and type(name.name) == "string" then
        state.char_name = name.name
    end
    local vitals = gmcp.Char.Vitals
    if type(vitals) == "table" and type(vitals.xp) == "number" then
        state.current_xp = vitals.xp
        state.last_xp = vitals.xp
    end
end

local pending_kill = false
local lines_since_share = 0
local prev_line = ""

local function reset()
    state.current_xp = nil
    state.last_xp = nil
    state.recent_kills = {}
    pending_kill = false
    lines_since_share = 0
    prev_line = ""
end

local function starts_with(text, prefix)
    return text:sub(1, #prefix) == prefix
end

local function kill_name(line)
    local marker = line:find(" is dead! R.I.P.", 1, true)
    if marker ~= nil then
        return line:sub(1, marker - 1)
    end
    marker = line:find(" disappears into nothing.", 1, true)
    if marker ~= nil then
        return line:sub(1, marker - 1)
    end
    marker = line:find(" has drawn his last breath! R.I.P.", 1, true)
    if marker ~= nil then
        return line:sub(1, marker - 1)
    end
    marker = line:find(" has drawn her last breath! R.I.P.", 1, true)
    if marker ~= nil then
        return line:sub(1, marker - 1)
    end
    return nil
end

local function checkpoint()
    if state.current_xp == nil or state.last_xp == nil then
        return nil
    end
    local gained = state.current_xp - state.last_xp
    state.last_xp = state.current_xp
    return gained
end

-- MMapper's AdventureSession::formatPoints.
local function format_points(points)
    local value = math.abs(points)
    if value < 1000 then
        return string.format("%.0f", points)
    end
    if value < 20000 then
        return string.format("%.1f", points / 1000) .. "k"
    end
    return string.format("%.0f", points / 1000) .. "k"
end

local function append_xp(out, victim)
    local gained = checkpoint()
    local xp = (gained ~= nil and gained > 0) and gained or nil
    local text = xp ~= nil and format_points(xp) or "?"
    local annotation = {
        kind = "mume.trophy",
        text = victim,
        render = { format = "callout", text = text .. " XP" },
    }
    if xp ~= nil then
        annotation.value = xp
    end
    out:annotate(annotation)
    table.insert(state.recent_kills, 1, { name = victim, xp = xp })
    if #state.recent_kills > MAX_KILLS then
        table.remove(state.recent_kills)
    end
end

local function process_line(line, out)
    local previous = prev_line
    prev_line = line

    -- KillAndXPParser.
    if starts_with(line, SHARE_MOB) or starts_with(line, SHARE_PLAYER) then
        pending_kill = true
        lines_since_share = 0
        return
    end

    if pending_kill then
        lines_since_share = lines_since_share + 1
        if lines_since_share > 5 then
            pending_kill = false
        else
            local victim = kill_name(line)
            if victim ~= nil then
                pending_kill = false
                append_xp(out, victim)
                return
            end
        end
    end

    -- Other XP checkpoints, in MMapper's parser order.
    if starts_with(line, LEVEL) then
        checkpoint()
        return
    end
    if starts_with(previous, ACHIEVEMENT) then
        checkpoint()
        return
    end
    if starts_with(line, TASK) then
        checkpoint()
        return
    end
    if starts_with(line, DIED) then
        checkpoint()
        return
    end
end

if gmcp and gmcp.receive then
    gmcp.receive("Char.Vitals", function(data)
        if type(data) ~= "table" or type(data.xp) ~= "number" then
            return
        end
        state.current_xp = data.xp
        if state.last_xp == nil then
            state.last_xp = data.xp
        end
    end)

    gmcp.receive("Char.Name", function(data)
        if type(data) ~= "table" or type(data.name) ~= "string" then
            return
        end
        if state.char_name == nil then
            state.char_name = data.name
        elseif data.name ~= state.char_name then
            state.char_name = data.name
            reset()
        end
    end)
end

if gmcp and gmcp.register then
    gmcp.register("Char.Vitals")
    gmcp.register("Char.Name")
end

alias_literal("kills", function(matches)
    if #matches > 1 then
        print("usage: kills [count]\n")
        return
    end

    local count = DEFAULT_KILLS
    if matches[1] ~= nil then
        local requested = tonumber(matches[1])
        if requested == nil or requested < 1 or requested % 1 ~= 0 then
            print("usage: kills [count]\n")
            return
        end
        count = requested
    end

    if #state.recent_kills == 0 then
        print("No kills recorded.\n")
        print("\n")
        return
    end

    count = math.min(count, #state.recent_kills)
    print("Recent kills:\n")
    for index = 1, count do
        local entry = state.recent_kills[index]
        local xp = entry.xp ~= nil and format_points(entry.xp) or "?"
        print(string.format("%2d. %s [%s xp]\n", index, entry.name, xp))
    end
    print("\n")
end)

trigger_literal("", function(_, line, out)
    if out:is_prompt() then
        return
    end
    process_line(line, out)
end)

script_banner("kills [count]; xp per kill")
