-- A tiny kill target.
local target = nil

echo("🎯 target.luau loaded. `t <name>` sets a target; `k` or `2` kills it.")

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
    echo("🎯 Target set: " .. target)
end)

local function kill(matches)
    local name = table.concat(matches, " ")
    if name == "" then
        name = target
    end
    if not name or name == "" then
        echo("🎯 No target set. Use `t <name>` first.")
        return
    end
    local command = "kill " .. name
    echo("> " .. command)
    send(command)
end

alias_literal("k", kill)
alias_literal("2", kill)
