-- Append the herb's short name to its room description.
--
-- MUME shows herbs as ordinary room descriptions. This table maps the
-- description line to the name used in herblores, so the line reads:
--
--   A small plant grows here, ... [athelas]
--
-- Sources:
--   https://github.com/MUME/mushclient-mume/blob/master/worlds/plugins/mume_herb_substitutions.xml
--   https://docs.mume.org/wiki/pages/Herb

local herbs = {
    { "A small plant grows here, with long, pointed leaves and flowers at its top.", "athelas" },
    { "A dark green, foul-smelling shrub grows to about a foot in height.", "baneberries" },
    { "A large shrub covered with dark violet berries grows here.", "belladonna" },
    { "A large thorny branched shrub is growing here.", "blackberries" },
    { "A shrub with maple-like leaves is growing here.", "blackcurrant" },
    { "A black, thorny bush grows here, enshrouded in a murky gloom.", "blackflower" },
    { "A dense carpet of blue flowers dip their heads in the breeze.", "bluebells" },
    { "A low shrub with bright green, oblong leaves is growing here.", "blueberries" },
    { "Clusters of slender stems and tall leaves thrive in the mud and shallows.", "bulrushes" },
    { "Yellow flowers, with grey-green foliage, grow in clusters here.", "buttercups" },
    { "A small flower grows here, with a purple bloom and wide leaves.", "cardamom" },
    { "A large shrub grows here, its branches loosely spreading.", "cherries" },
    { "A bag of cinnamon lies here.", "cinnamon" },
    { "A small cluster of clover grows here.", "clover" },
    { "Some small cloves are lying here.", "cloves" },
    { "A sturdy plant grows to a height of almost a yard.", "comfrey" },
    { "A short plant, with lance-shaped leaves, waves its purple petals in the breeze.", "coneflower" },
    { "A tall, stately, dome-topped tree grows here.", "conker" },
    { "A man's-waist high evergreen shrub grows here, with bright green branches.", "coriander" },
    { "A band of small flowers is lying here.", "daisy-chain" },
    { "Delicate golden blooms adorn the ground like a cascade of stars.", "elanor" },
    { "A tall shrub with strong-smelling foliage is growing here.", "elderberries" },
    { "A cluster of dark green, feathery fronds flourishes in the shade.", "ferns" },
    { "A tall plant grows here, with grey-green leaves and grey flowers.", "figwort" },
    { "A bushy plant grows here, with tall clusters of yellow flowers.", "foxtail" },
    { "A slender plant, with white flowers at the top, grows here.", "foxglove" },
    { "A slender plant grows here, a single cluster of flowers atop its narrow stem.", "ginseng" },
    { "A small and tough weed grows here.", "goosegrass" },
    { "Some plump of juicy grapes are growing here.", "grapes" },
    { "Some plump and juicy grapes are growing here.", "grapes" },
    { "A small, sickly green mushroom grows here.", "green mushroom" },
    { "A long-stemmed plant tipped with bright orange flowers is growing here.", "hawkweed" },
    { "A reddish-brown shrub with purplish-pink flowers grows here.", "heather" },
    { "A tall plant with a perfectly smooth stem gracefully marks the landscape.", "hemlock" },
    { "A tall silvery plant grows here, surrounded by mist.", "hithlain" },
    { "A sad-looking misty plant is lying on the ground, its stem broken off.", "hithlain" },
    { "A bright green holly bush is growing here.", "hollyberries" },
    { "A large shrub grows here, filling the air with a heavy scent.", "honeysuckle" },
    { "A holly bush with dark green leaves is growing here.", "inkberries" },
    { "A beautiful, ivory coloured rose with a tint of crimson is blossoming here.", "ivory rose" },
    { "A short evergreen plant, with slightly bluish needles, grows here.", "juniper" },
    { "A grouping of soft pink flowers radiates a sweet fragrance.", "lissuin" },
    { "A thin, hairy plant, with small, oval leaves, grows here.", "marjoram" },
    { "Some dried mauve petals can be found here.", "mauve petals" },
    { "A slender plant grows here, with clusters of tiny pink flowers atop its stem.", "milkweed" },
    { "A clean fragrance drifts up from a thick clump of leaves.", "mint" },
    { "A round tangle with waxy leaves and white berries grows on a branch nearby.", "mistletoe" },
    { "Several blooms of snow-white and palest green cover the ground.", "niphredil" },
    { "An orchid of light violet petals blossoms nearby.", "orchid" },
    { "A small pile of pungent red powder lies here.", "paprika" },
    { "A patch of moss grows here on a wet, flat stone.", "phosphorescent moss" },
    { "Some orange-red blossoms grow amid grey-green foliage.", "poppy" },
    { "A long-stemmed plant that branches into many bright yellow flowers grows here.", "ragwort" },
    { "A detached red rose is lying here.", "red rose" },
    { "A woody evergreen plant grows here, with many stems reaching upward.", "rosemary" },
    { "A waist-high evergreen shrub grows here, with thick, reaching branches.", "sage" },
    { "A cluster of white star-shaped forget-me-nots fluorish here in reminiscence.", "simbelmyne" },
    { "Some delicious wild strawberries grow on the ground.", "strawberries" },
    { "A small evergreen plant grows here, its woody stems reaching two feet.", "tarragon" },
    { "Prickly, white-stemned plants, with blue flower heads grow in abundance.", "thistles" },
    { "Prickly, white-stemmed plants, with blue flower heads grow in abundance.", "thistles" },
    { "A low, many-branched shrub covers the ground here.", "thyme" },
    { "A flowering plant grows here, its fern-like foliage dancing in the breeze.", "valerian" },
    { "A long brown bean, emitting a pleasant scent, is here.", "vanilla" },
    { "A blooming water-lily floats on the surface of the water.", "water-lily" },
    { "A detached white rose is lying here.", "white rose" },
    { "A bright red mushroom is growing here.", "agaric" },
    { "A very short plant with bright white flowers is growing here.", "anemone" },
}

local function register(description, name)
    trigger_literal(description, function(_, _, out)
        out:append(" [" .. name .. "]")
    end)
end

for _, herb in ipairs(herbs) do
    register(herb[1], herb[2])
end

script_banner("herb names")
