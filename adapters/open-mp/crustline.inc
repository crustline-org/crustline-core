#if defined _crustline_included
	#endinput
#endif
#define _crustline_included

/// Room for the key of a player, with the zero at the end.
#define CRUSTLINE_KEY_SIZE (65)

/// Whether the player has signed in with a Crustline identity. The answer is
/// ready in OnPlayerConnect and does not change until the player leaves.
native bool:Crustline_IsSignedIn(playerid);

/// Gives the key by which this server knows the player: 64 hexadecimal digits.
/// It is the same at every visit, whatever nickname the player chooses, so it
/// can identify an account in a database. Other servers see another key.
/// Returns false if the player has not signed in or `key` is too small.
native bool:Crustline_GetKey(playerid, key[], size = sizeof (key));
