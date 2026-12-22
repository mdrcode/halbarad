-- A tiny kill target.
-- Global so the target survives /scripts reload.
target = target or nil

local function refresh_target_status()
    mume_target_status = target and ("target: " .. target) or "target:"
end

refresh_target_status()

script_banner("t <name>; t0 clear; k/2 kill; bs backstab; xx exa; sh shoot")

alias_literal("t", function(matches)
    local name = table.concat(matches, " ")
    if name == "" then
        if target then
            echo("🎯 Target: " .. target)
        else
            echo("🎯 No target set.")
        end
        return
    end
    target = name
    refresh_target_status()
    echo("🎯 Target set: " .. target)
end)

alias_literal("t0", function()
    target = nil
    refresh_target_status()
    echo("🎯 Target cleared.")
end)

local function send_command(verb, matches)
    local name = table.concat(matches, " ")
    if name == "" then
        name = target
    end
    if not name or name == "" then
        echo("🎯 No target set. Use `t <name>` first.")
        return
    end
    local command = verb .. " " .. name
    echo("> " .. command)
    send(command)
end

local function kill(matches)
    send_command("kill", matches)
end

alias_literal("k", kill)
alias_literal("2", kill)
alias_literal("bs", function(matches)
    send_command("backstab", matches)
end)
alias_literal("xx", function(matches)
    send_command("exa", matches)
end)
alias_literal("sh", function(matches)
    send_command("shoot", matches)
end)
