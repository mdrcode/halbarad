-- A tiny kill target.
-- Global so the target survives /reload.
target = target or nil

local function refresh_target_status()
    mume_target_status = target and ("t: " .. target) or ""
end

refresh_target_status()

echo("🎯 target.luau loaded. `t <name>` sets a target; `t0` clears it; `k`/`2` kills it; `xx` examines it; `sh` shoots it.")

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
alias_literal("xx", function(matches)
    send_command("exa", matches)
end)
alias_literal("sh", function(matches)
    send_command("shoot", matches)
end)
