-- Add a little sparkle to the transcript.
script_banner("Try `sparkle` or `sparkle the cat`")

alias([[^sparkle\s*(.*)$]], function(matches)
    local target = matches[1]
    if target == "" then
        target = "the room"
    end
    echo("✨ You sparkle at " .. target .. ".")
end)
