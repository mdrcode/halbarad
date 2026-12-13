-- Detect the player's not-fighting -> fighting transition from MUME Char.Vitals.
--
-- Load with: /load mume_dev/scripts/combat.luau
--
-- Char.Vitals.position is "fighting" while in combat; opponent is the short
-- name of the current opponent. The first Char.Vitals only establishes a
-- baseline, so loading this script mid-fight does not fire immediately.
-- Only the start transition is announced.

local was_fighting = nil

local function fighting_state(data)
    if type(data) ~= "table" then
        return nil
    end

    local position = data.position
    local opponent = data.opponent
    if position == nil and opponent == nil then
        -- Partial update with no combat fields; keep the previous state.
        return nil
    end

    return position == "fighting"
        or (type(opponent) == "string" and opponent ~= "")
end

local function announce_start(opponent)
    local message = opponent ~= nil and ("Combat started: " .. opponent) or "Combat started"
    echo(message)
    notify("Combat", message)
end

if gmcp and gmcp.on_ready then
    gmcp.on_ready(function()
        gmcp.register("Char.Vitals")
    end)
end

if gmcp and gmcp.receive then
    gmcp.receive("Char.Vitals", function(data)
        local now = fighting_state(data)
        if now == nil then
            return
        end

        if was_fighting == false and now then
            announce_start(type(data.opponent) == "string" and data.opponent or nil)
        end

        was_fighting = now
    end)
end

script_banner("combat transition detector")
