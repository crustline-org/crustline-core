-- Connects an AmericasM server to its Crustline node: a ban at the node also
-- holds at AmericasM's own way in, and the node hears how many people play.
--
-- Players at the door of the node have an address there that belongs to them
-- alone, and the node says whose it is. So nobody has to show who they are.

local LOOK_EVERY = 2000
-- The node takes a server for stopped after a minute of silence.
local STATUS_EVERY = 20000

local node = GetConvar("crustline_node", "http://127.0.0.1:7444")
local token = GetConvar("crustline_token", "")
if token == "" then
    print("set crustline_token under [convars] in server.toml, see the README")
    return
end

local function recall(name)
    local ok, kept = pcall(json.decode, GetResourceKvpString(name) or "")
    return ok and type(kept) == "table" and kept or {}
end

-- By Crustline key. Kept, so that a ban also holds when the server starts
-- without the node.
local bans = recall("bans")

local function ask(method, what, body, done)
    local headers = { Authorization = "Bearer " .. token, ["Content-Type"] = "application/json" }
    local id, refusal = PerformHttpRequest(node .. "/local/v1/" .. what, function(status, text, _, why)
        local ok, answer = pcall(json.decode, text or "")
        if not ok or type(answer) ~= "table" then
            answer = {}
        end
        done(status, answer, tostring(why or answer.message or "status " .. tostring(status)))
    end, method, body and json.encode(body) or "", headers)
    if not id then
        done(0, {}, tostring(refusal))
    end
end

-- Says each change once, not at every attempt.
local said = {}
local function report(about, words)
    if said[about] ~= words then
        said[about] = words
        print(words)
    end
end

-- The AmericasM key of a player, and the address if scripts may see it.
local function identity(player)
    local key, address
    for _, identifier in ipairs(GetPlayerIdentifiers(player) or {}) do
        local kind, value = identifier:match("^(%a+):(.+)$")
        if kind == "cta" then
            key = identifier
        elseif kind == "ip" then
            address = value
        end
    end
    return key, address
end

-- An AmericasM key can belong to several Crustline keys, for example of a
-- family with one computer.
local function links_of(key)
    return key and recall("link:" .. key) or {}
end

local function link(key, player)
    local links = links_of(key)
    for _, known in ipairs(links) do
        if known == player then
            return
        end
    end
    links[#links + 1] = player
    SetResourceKvp("link:" .. key, json.encode(links))
end

local function ban_of(key)
    for _, player in ipairs(links_of(key)) do
        local ban = bans[player]
        if ban and (not ban.expires or ban.expires > os.time() * 1000) then
            return ban
        end
    end
    return nil
end

local function words(ban)
    local reason = (ban.reason or ""):gsub("%c", " ")
    return "You are banned from this server" .. (reason == "" and "." or ": " .. reason)
end

local function remove_banned()
    for _, id in ipairs(GetPlayers()) do
        local ban = ban_of((identity(id)))
        if ban then
            print("#" .. id .. " is banned at the Crustline node")
            -- It does nothing for a number in a string, as GetPlayers has them.
            DropPlayer(math.tointeger(tonumber(id)), words(ban))
        end
    end
end

-- Players whose address has been looked up. The door may give the address to
-- somebody else once this visit is over, so it counts only once.
local is_known = {}

local function link_players()
    local waiting = {}
    for _, id in ipairs(GetPlayers()) do
        if not is_known[id] then
            local key, address = identity(id)
            if not address then
                report("address", "set script_player_ips = true under [security], or bans at the node hold only at the door")
            elseif not address:find("^127%.") then
                is_known[id] = true
            elseif key then
                waiting[#waiting + 1] = { id = id, key = key, address = address }
            end
        end
    end
    if #waiting == 0 then
        return
    end
    ask("GET", "door/players", nil, function(status, answer)
        if status ~= 200 or type(answer.players) ~= "table" then
            return
        end
        local at = {}
        for _, visitor in ipairs(answer.players) do
            at[visitor.address] = visitor.player
        end
        for _, player in ipairs(waiting) do
            -- They may have left while the node answered.
            if identity(player.id) == player.key then
                is_known[player.id] = true
                if at[player.address] then
                    link(player.key, at[player.address])
                end
            end
        end
        remove_banned()
    end)
end

local function is_same(one, other)
    for player, ban in pairs(one) do
        local known = other[player]
        if not known or known.reason ~= ban.reason or known.expires ~= ban.expires then
            return false
        end
    end
    return true
end

local is_asking = false
local function read_bans()
    if is_asking then
        return
    end
    is_asking = true
    ask("GET", "bans", nil, function(status, answer, why)
        is_asking = false
        if status ~= 200 or type(answer.bans) ~= "table" then
            report("node", "no bans from the Crustline node: " .. why)
            return
        end
        report("node", "connected to the Crustline node")
        local new = {}
        for _, ban in ipairs(answer.bans) do
            -- Nothing is a value of its own in an answer, not `nil`.
            new[ban.player] = {
                reason = type(ban.reason) == "string" and ban.reason or nil,
                expires = tonumber(ban.expires),
            }
        end
        if not (is_same(new, bans) and is_same(bans, new)) then
            bans = new
            SetResourceKvp("bans", json.encode(bans))
            remove_banned()
        end
    end)
end

local function tell_status()
    local count = #GetPlayers()
    local most = math.max(GetConvarInt("sv_maxclients", 64), count)
    ask("PUT", "status", { players = count, max_players = most }, function(status, _, why)
        if status ~= 200 then
            report("status", "the Crustline node does not take the number of players: " .. why)
        end
    end)
end

AddEventHandler("playerConnecting", function(_, _, deferrals)
    local ban = ban_of((identity(source)))
    if ban then
        deferrals.done(words(ban))
    end
end)

AddEventHandler("playerDropped", function()
    is_known[tostring(source)] = nil
end)

local function say(player, text)
    if player == 0 then
        print(text)
    else
        TriggerClientEvent("cta:ui:chatMessage", player, "Crustline", text)
    end
end

-- `30m`, `12h` and `7d`.
local UNITS = { m = 60, h = 3600, d = 86400 }

RegisterCommand("crustban", function(player, args)
    local id = tostring(args[1] or ""):match("^#?(%d+)$")
    local key = id and identity(id)
    if not key then
        say(player, "Use crustban <player number> [length] [reason]")
        return
    end
    local links = links_of(key)
    if #links == 0 then
        say(player, "This player has never come through the door of Crustline. Use ban.")
        return
    end
    local first, expires = 2, nil
    local number, unit = tostring(args[2] or ""):match("^(%d+)([mhd])$")
    if number then
        first = 3
        expires = (os.time() + math.tointeger(tonumber(number)) * UNITS[unit]) * 1000
    end
    local reason = table.concat(args, " ", first)
    for _, linked in ipairs(links) do
        ask("POST", "bans/add", { player = linked, reason = reason, expires = expires }, function(status, _, why)
            say(player, status == 200 and "Banned at both ways in." or "Not banned: " .. why)
            read_bans()
        end)
    end
end, true)

CreateThread(function()
    local since = STATUS_EVERY
    while true do
        read_bans()
        link_players()
        since = since + LOOK_EVERY
        if since >= STATUS_EVERY then
            since = 0
            tell_status()
        end
        Wait(LOOK_EVERY)
    end
end)
