-- Hands over the code from the sign-in, so that the player need not type it.
-- The launcher has put it into what this script keeps for this server.
--
-- `store` is missing in old games. The player can then use /crustline.
local code = store and store.get("code")
if code then
	store.set("code", nil)
	net.emit("crustline:code", code)
end
