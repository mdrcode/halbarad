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

local SHARE_MOB = "You receive your share of experience."
local SHARE_PLAYER = "You feel more experienced."
local LEVEL = "You gain a level!"
local ACHIEVEMENT = "You achieved something new!"
local TASK = "With the task complete, you feel more"
local DIED = "You are dead! Sorry..."

local current_xp = nil
local last_xp = nil
local pending_kill = false
local lines_since_share = 0
local prev_line = ""
local char_name = nil

local function reset()
    current_xp = nil
    last_xp = nil
    pending_kill = false
    lines_since_share = 0
    prev_line = ""
end

local function starts_with(text, prefix)
    return text:sub(1, #prefix) == prefix
end

local function is_kill(line)
    return line:find(" is dead! R.I.P.", 1, true) ~= nil
        or line:find(" disappears into nothing.", 1, true) ~= nil
        or line:find(" has drawn his last breath! R.I.P.", 1, true) ~= nil
        or line:find(" has drawn her last breath! R.I.P.", 1, true) ~= nil
end

local function checkpoint()
    if current_xp == nil or last_xp == nil then
        return nil
    end
    local gained = current_xp - last_xp
    last_xp = current_xp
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

local function append_xp(out)
    local gained = checkpoint()
    local text = (gained ~= nil and gained > 0) and format_points(gained) or "?"
    out:append(" [" .. text .. " xp]")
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
        elseif is_kill(line) then
            pending_kill = false
            append_xp(out)
            return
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
        current_xp = data.xp
        if last_xp == nil then
            last_xp = data.xp
        end
    end)

    gmcp.receive("Char.Name", function(data)
        if type(data) ~= "table" or type(data.name) ~= "string" then
            return
        end
        if char_name == nil then
            char_name = data.name
        elseif data.name ~= char_name then
            char_name = data.name
            reset()
        end
    end)
end

if gmcp and gmcp.on_ready then
    gmcp.on_ready(function()
        gmcp.register("Char.Vitals")
        gmcp.register("Char.Name")
    end)
end

trigger_literal("", function(_, line, out)
    if out:is_prompt() then
        return
    end
    process_line(line, out)
end)

script_banner("xp per kill")
