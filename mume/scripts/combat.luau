-- MUME target memory, target command aliases, and combat transition detector.
--
-- Load with: /scripts load mume/scripts/combat.luau
--
-- Target globals survive /scripts reload. Char.Vitals.position is "fighting"
-- while in combat; opponent is the short name of the current opponent. The
-- first combat-bearing Char.Vitals only establishes a baseline, so loading
-- this script mid-fight does not fire immediately. Only the start transition
-- is notified.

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
    notify("Combat", message)
end

local function unmodified_target(name)
    local _, rest = name:match("^(%d+)%.(.+)$")
    return rest or name
end

target = target or nil
base_target = base_target or (target and unmodified_target(target)) or nil

local function refresh_target_status()
    mume_target_status = target and ("target: " .. target) or "target:"
end

local function set_target_modifier(modifier)
    if not base_target or base_target == "" then
        print("🎯 No target set. Use `t <name>` first.\n")
        return
    end
    if modifier == "1" then
        target = base_target
    else
        target = modifier .. "." .. base_target
    end
    refresh_target_status()
    print("🎯 Target set: " .. target .. "\n")
end

refresh_target_status()

local function set_target(name)
    base_target = unmodified_target(name)
    target = name
    refresh_target_status()
    print("🎯 Target set: " .. target .. "\n")
end

alias_literal("t", function(matches)
    local name = table.concat(matches, " ")
    if name == "" then
        if target then
            print("🎯 Target: " .. target .. "\n")
        else
            print("🎯 No target set.\n")
        end
        return
    end
    set_target(name)
end)

local function target_shorthand(pattern, name)
    alias_literal(pattern, function()
        set_target(name)
    end)
end

target_shorthand("tor", "orc")
target_shorthand("ttr", "troll")
target_shorthand("tan", "animal")
target_shorthand("tsw", "shadow")
target_shorthand("tma", "man")
target_shorthand("twg", "warg")
target_shorthand("to", "*orc*")
target_shorthand("tt", "*troll*")
target_shorthand("tm", "*man*")

alias_literal("t0", function()
    base_target = nil
    target = nil
    refresh_target_status()
    print("🎯 Target cleared.\n")
end)

alias("^t([1-9][0-9]*)$", function(matches)
    set_target_modifier(matches[1])
end)

local function send_command(verb, matches)
    local name = table.concat(matches, " ")
    if name == "" then
        name = target or ""
    end
    local command = name ~= "" and (verb .. " " .. name) or verb
    print("> " .. command .. "\n")
    send(command)
end

local function kill(matches)
    send_command("kill", matches)
end

alias_literal("k", kill)
alias_literal("2", kill)
alias_literal("tk", function(matches)
    local name = table.concat(matches, " ")
    if name ~= "" then
        set_target(name)
    end
    send_command("kill", matches)
end)
alias_literal("bs", function(matches)
    send_command("backstab", matches)
end)
alias_literal("xx", function(matches)
    send_command("exa", matches)
end)
alias_literal("sh", function(matches)
    send_command("shoot", matches)
end)
alias_literal("vv", function(matches)
    send_command("track", matches)
end)
alias_literal("zz", function(matches)
    send_command("pursue", matches)
end)
local function bash(matches)
    local name = table.concat(matches, " ")
    if name == "" and target and not was_fighting then
        name = target
    end
    local command = name ~= "" and ("bash " .. name) or "bash"
    print("> " .. command .. "\n")
    send(command)
end

alias_literal("bash", bash)
alias_literal("1", bash)

if gmcp and gmcp.register then
    gmcp.register("Char.Vitals")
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

script_banner(
    "t <name>; tk <name>; t<N> modifier; t0 clear; tor/ttr/tan/tsw/tma/twg; to/tt/tm; k/2 kill; bs backstab; xx exa; sh shoot; vv track; zz pursue; bash/1 bash; combat start notify"
)
