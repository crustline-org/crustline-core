// The connection to the Crustline node (crustd) on this machine.
//
// Nothing here knows about open.mp. A thread of its own waits for bans, and
// the game server collects them when it suits it.

#pragma once

#include <condition_variable>
#include <cstdint>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <unordered_set>
#include <variant>
#include <vector>

namespace httplib
{
class Client;
}

namespace crustline
{

/// Whether a nickname has the form of a token. The Crustline client starts the
/// game with a token in place of the nickname.
bool isToken(std::string_view name);

/// A player who has proven to the node who they are.
struct Admission
{
	/// The key by which this server knows the player, 64 hexadecimal digits.
	std::string player;
	/// Empty if the player has not chosen one.
	std::string nickname;
};

struct Ban
{
	std::string player;
	/// UTF-8, one line. Can be empty.
	std::string reason;
	/// Unix milliseconds, or nothing if the ban does not end by itself.
	std::optional<uint64_t> expires;
};

enum class Refusal
{
	/// The token is unknown, used or too old.
	Token,
	/// The node does not answer, or not as expected.
	Unavailable,
};

/// For the log of the server.
struct Note
{
	bool isProblem;
	std::string text;
};

struct Settings
{
	std::string host;
	int port;
	/// What `crustd adapter add` has printed.
	std::string token;
};

/// Reads HOST:PORT. Only addresses of this machine are possible, because the
/// connection is not encrypted.
std::optional<Settings> parseSettings(const std::string& address, std::string token);

class Node
{
public:
	explicit Node(const Settings& settings);
	~Node();
	Node(const Node&) = delete;
	Node& operator=(const Node&) = delete;

	/// Exchanges the token for the player it was given to. Waits for the node,
	/// but not longer than a fraction of a second.
	std::variant<Admission, Ban, Refusal> admit(const std::string& token);

	/// The player has left the game.
	void forget(const std::string& player);

	/// New bans of players who were admitted and are not forgotten.
	std::vector<Ban> takeBans();

	std::vector<Note> takeNotes();

private:
	void watch();
	/// Returns false if the node has to be asked again later.
	bool waitForEvents(std::string& cursor);
	bool checkPresent();
	void reportGone();
	void add(Ban ban);
	void setConnected(bool connected, const std::string& problem = {});

	std::unique_ptr<httplib::Client> requests_;
	std::unique_ptr<httplib::Client> events_;

	/// Protects everything below.
	std::mutex mutex_;
	std::condition_variable stopped_;
	bool isStopping_ = false;
	bool hasEnded_ = false;
	std::unordered_set<std::string> present_;
	/// Players whom the node still believes to be in the game.
	std::vector<std::string> gone_;
	std::vector<Ban> bans_;
	std::vector<Note> notes_;
	std::string lastProblem_;
	/// While this is false, a ban could be missed, so nobody is admitted.
	bool isConnected_ = false;

	std::thread thread_;
};

}
