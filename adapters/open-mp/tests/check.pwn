// Prints what a game mode learns about the players.

#include <open.mp>
#include <crustline>

main() {}

public OnPlayerConnect(playerid)
{
	new name[MAX_PLAYER_NAME + 1], key[CRUSTLINE_KEY_SIZE], small[64];
	GetPlayerName(playerid, name, sizeof (name));
	Crustline_GetKey(playerid, key);
	printf("check: %s signed_in=%d key=%s small=%d", name, Crustline_IsSignedIn(playerid), key, Crustline_GetKey(playerid, small));
	return 1;
}
