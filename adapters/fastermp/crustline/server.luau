-- Connects a FasterMP server to its Crustline node: a ban at the node also holds
-- at FasterMP's own way in, and the node hears how many people play.
--
-- A script does not see from where a player comes, so the player shows once who
-- they are, with the code that the node gives at the sign-in.

local BANS_EVERY = 2000
-- The node takes a server for stopped after a minute of silence.
local STATUS_EVERY = 20000
local CODE_LENGTH = 20

if not convar then
	print("this server is too old for Crustline: update FasterMP")
	return
end
local node = convar.get("crustline_node", "http://127.0.0.1:7444")
local token = convar.get("crustline_token")
local max_players = tonumber(convar.get("crustline_max_players", "64")) or 64
if not token then
	print("set crustline_token under [convars] in server.toml, see the README")
	return
end

-- By Crustline key. Kept, so that a ban also holds when the server starts
-- without the node.
local bans = store.get("bans") or {}

local function ask(method, what, body, done)
	http.request({
		url = node .. "/local/v1/" .. what,
		method = method,
		headers = { Authorization = "Bearer " .. token, ["Content-Type"] = "application/json" },
		body = body and json.encode(body),
	}, function(status, text, _, why)
		local ok, answer = pcall(json.decode, text or "")
		if not ok or type(answer) ~= "table" then
			answer = {}
		end
		done(status, answer, why or answer.message or "status " .. status)
	end)
end

-- Says each change once, not at every attempt. "" until the first answer.
local problem = ""
local function report(new)
	if new ~= problem then
		print(new or "connected to the Crustline node")
		problem = new
	end
end

local function say(id, text)
	if id == 0 then
		print(text)
	else
		notice(id, text)
	end
end

-- A FasterMP key can belong to several Crustline keys, for example of a family
-- with one computer.
local function links_of(key)
	return key and store.get("link:" .. key) or {}
end

local function ban_of(key)
	for _, player in links_of(key) do
		local ban = bans[player]
		if ban and (not ban.expires or ban.expires > os.time() * 1000) then
			return ban
		end
	end
	return nil
end

local function words(ban)
	local reason = string.gsub(ban.reason or "", "%c", " ")
	return "You are banned from this server" .. (if reason == "" then "." else ": " .. reason)
end

local function remove_banned()
	for _, p in players() do
		local ban = ban_of(p.key)
		if ban then
			print("#" .. p.id .. " is banned at the Crustline node")
			kick(p.id, words(ban))
		end
	end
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
			report("no bans from the Crustline node: " .. why)
			return
		end
		report(nil)
		local new, is_changed = {}, false
		for _, ban in answer.bans do
			new[ban.player] = { reason = ban.reason, expires = ban.expires }
			local old = bans[ban.player]
			is_changed = is_changed or not old or old.reason ~= ban.reason or old.expires ~= ban.expires
		end
		for player in bans do
			is_changed = is_changed or not new[player]
		end
		if is_changed then
			bans = new
			store.set("bans", bans)
			remove_banned()
		end
	end)
end

local function tell_status()
	local count = #players()
	local status = { players = count, max_players = math.max(max_players, count) }
	ask("PUT", "status", status, function(status, _, why)
		if status ~= 200 then
			report("the Crustline node does not take the number of players: " .. why)
		end
	end)
end

on("player_connecting", function(p)
	local ban = ban_of(p.key)
	if ban then
		return false, words(ban)
	end
	return nil
end)

local function take_code(id, code)
	local p = player(id)
	if not p or not p.key then
		return
	end
	code = if type(code) == "string" then string.upper(code) else ""
	if #code ~= CODE_LENGTH or string.find(code, "[^A-Z2-7]") then
		say(id, "Use /crustline CODE, with the code that your launcher shows.")
		return
	end
	-- The node takes each code once, so nobody can use one that was seen here.
	ask("POST", "token/verify", { token = code }, function(status, answer, why)
		if status ~= 200 then
			say(id, "Crustline did not take the code: " .. why)
			return
		end
		local links = links_of(p.key)
		if not table.find(links, answer.player) then
			table.insert(links, answer.player)
			store.set("link:" .. p.key, links)
		end
		say(id, "This server knows your Crustline key now.")
		remove_banned()
	end)
end

-- For a program that hands the code over, so that nobody has to type it.
net.on("crustline:code", take_code)
register_command("crustline", function(id, args)
	take_code(id, args[1])
end, { help = "Show this server your Crustline key", usage = "/crustline <code>" })

-- `30m`, `12h` and `7d`, as in FasterMP's own /ban.
local UNITS = { m = 60, h = 3600, d = 86400 }

register_command("crustban", function(id, args)
	local target = tonumber(string.match(args[1] or "", "^#(%d+)$") or "")
	local p = target and player(target)
	if not p then
		say(id, "Use /crustban #id [length] [reason]")
		return
	end
	local links = links_of(p.key)
	if #links == 0 then
		say(id, "This player has not shown a Crustline key. Use /ban.")
		return
	end
	local first, expires = 2, nil
	local number, unit = string.match(args[2] or "", "^(%d+)([mhd])$")
	if number then
		first = 3
		expires = (os.time() + tonumber(number) * UNITS[unit]) * 1000
	end
	local reason = table.concat(args, " ", first)
	for _, link in links do
		ask("POST", "bans/add", { player = link, reason = reason, expires = expires }, function(status, _, why)
			say(id, if status == 200 then p.name .. " is banned at both ways in." else "Not banned: " .. why)
			read_bans()
		end)
	end
end, {
	restricted = true,
	help = "Ban a player at both ways into the server",
	usage = "/crustban #id [length] [reason]",
	details = { "length: 30m, 12h or 7d; none bans for good", "To lift a ban, use the Crustline panel" },
})

read_bans()
tell_status()
on("player_joined", tell_status)
on("player_left", tell_status)
set_interval(BANS_EVERY, read_bans)
set_interval(STATUS_EVERY, tell_status)
