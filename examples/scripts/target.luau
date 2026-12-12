-- A tiny kill target.
local target = nil

echo("🎯 target.luau loaded. `t <name>` sets a target; `k` kills it.")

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

alias_literal("k", function(matches)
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
end)
