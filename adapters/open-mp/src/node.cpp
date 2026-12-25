#include "node.hpp"

#include <algorithm>
#include <charconv>
#include <chrono>
#include <utility>

#include <httplib.h>
#include <json.hpp>

namespace crustline
{

using Json = nlohmann::json;

namespace
{

constexpr size_t TOKEN_LENGTH = 20;
constexpr size_t KEY_LENGTH = 64;
/// The game stands still while a token is exchanged.
constexpr std::chrono::milliseconds ADMISSION_PATIENCE { 250 };
/// How long the node holds a request for events, in seconds.
constexpr int EVENTS_WAIT = 25;
constexpr std::chrono::seconds EVENTS_PATIENCE { EVENTS_WAIT + 10 };
constexpr std::chrono::seconds CONNECT_PATIENCE { 5 };
/// Between attempts to reach a node that is gone.
constexpr std::chrono::milliseconds RETRY { 500 };
/// Players in one request.
constexpr size_t CHECKED_TOGETHER = 50;

const char JSON_TYPE[] = "application/json";

Json parse(const std::string& text)
{
	return Json::parse(text, nullptr, false);
}

std::string stringAt(const Json& object, const char* name)
{
	const auto field = object.is_object() ? object.find(name) : object.end();
	return field != object.end() && field->is_string() ? field->get<std::string>() : std::string();
}

Ban readBan(const Json& object)
{
	Ban ban { stringAt(object, "player"), stringAt(object, "reason"), std::nullopt };
	const auto expires = object.find("expires");
	if (expires != object.end() && expires->is_number_unsigned())
	{
		ban.expires = expires->get<uint64_t>();
	}
	return ban;
}

bool isKey(const std::string& text)
{
	return text.size() == KEY_LENGTH && std::all_of(text.begin(), text.end(), [](char c)
			   {
				   return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f');
			   });
}

/// What went wrong, for the owner of the server.
std::string describe(const httplib::Result& result)
{
	if (!result)
	{
		return "it does not answer (" + httplib::to_string(result.error()) + "); is crustd running?";
	}
	if (result->status == 401)
	{
		return "it does not know the token in crustline.token";
	}
	const std::string message = stringAt(parse(result->body), "message");
	return "it answers with status " + std::to_string(result->status) + (message.empty() ? "" : ": " + message);
}

std::unique_ptr<httplib::Client> makeClient(const Settings& settings)
{
	auto client = std::make_unique<httplib::Client>(settings.host, settings.port);
	client->set_default_headers({ { "Authorization", "Bearer " + settings.token } });
	client->set_keep_alive(true);
	client->set_tcp_nodelay(true);
	return client;
}

}

bool isToken(std::string_view name)
{
	return name.size() == TOKEN_LENGTH && std::all_of(name.begin(), name.end(), [](char c)
			   {
				   return (c >= 'A' && c <= 'Z') || (c >= '2' && c <= '7');
			   });
}

std::optional<Settings> parseSettings(const std::string& address, std::string token)
{
	const size_t colon = address.rfind(':');
	if (colon == std::string::npos)
	{
		return std::nullopt;
	}
	const std::string host = address.substr(0, colon);
	if (host != "127.0.0.1" && host != "localhost")
	{
		return std::nullopt;
	}
	int port = 0;
	const char* end = address.data() + address.size();
	const auto [rest, error] = std::from_chars(address.data() + colon + 1, end, port);
	if (error != std::errc() || rest != end || port < 1 || port > 65535)
	{
		return std::nullopt;
	}
	return Settings { "127.0.0.1", port, std::move(token) };
}

Node::Node(const Settings& settings)
	: requests_(makeClient(settings))
	, events_(makeClient(settings))
{
	requests_->set_connection_timeout(ADMISSION_PATIENCE);
	requests_->set_read_timeout(ADMISSION_PATIENCE);
	requests_->set_write_timeout(ADMISSION_PATIENCE);
	events_->set_connection_timeout(CONNECT_PATIENCE);
	events_->set_read_timeout(EVENTS_PATIENCE);
	thread_ = std::thread([this]
		{
			watch();
		});
}

Node::~Node()
{
	{
		std::unique_lock lock(mutex_);
		isStopping_ = true;
		stopped_.notify_all();
		// A request that begins at this moment is not stopped by the first call.
		while (!hasEnded_)
		{
			lock.unlock();
			events_->stop();
			lock.lock();
			stopped_.wait_for(lock, std::chrono::milliseconds(10));
		}
	}
	thread_.join();
}

std::variant<Admission, Ban, Refusal> Node::admit(const std::string& token)
{
	{
		std::lock_guard lock(mutex_);
		if (!isConnected_)
		{
			return Refusal::Unavailable;
		}
	}
	const auto result = requests_->Post("/local/v1/token/verify", Json { { "token", token } }.dump(), JSON_TYPE);
	const Json answer = result ? parse(result->body) : Json();
	if (result && result->status == 200)
	{
		Admission admission { stringAt(answer, "player"), stringAt(answer, "nickname") };
		if (isKey(admission.player))
		{
			std::lock_guard lock(mutex_);
			present_.insert(admission.player);
			return admission;
		}
	}
	if (result && result->status == 403)
	{
		const std::string error = stringAt(answer, "error");
		if (error == "banned")
		{
			return readBan(answer);
		}
		if (error == "token_invalid")
		{
			return Refusal::Token;
		}
	}
	std::lock_guard lock(mutex_);
	notes_.push_back({ true, "The Crustline node could not check a player: " + describe(result) });
	return Refusal::Unavailable;
}

void Node::forget(const std::string& player)
{
	std::lock_guard lock(mutex_);
	if (present_.erase(player) != 0)
	{
		gone_.push_back(player);
	}
}

std::vector<Ban> Node::takeBans()
{
	std::lock_guard lock(mutex_);
	return std::exchange(bans_, {});
}

std::vector<Note> Node::takeNotes()
{
	std::lock_guard lock(mutex_);
	return std::exchange(notes_, {});
}

void Node::watch()
{
	std::string cursor;
	std::unique_lock lock(mutex_);
	while (!isStopping_)
	{
		lock.unlock();
		const bool isAnswered = waitForEvents(cursor);
		lock.lock();
		if (!isAnswered)
		{
			stopped_.wait_for(lock, RETRY, [this]
				{
					return isStopping_;
				});
		}
	}
	hasEnded_ = true;
	stopped_.notify_all();
}

bool Node::waitForEvents(std::string& cursor)
{
	std::string path = "/local/v1/events";
	if (!cursor.empty())
	{
		path += "?after=" + httplib::detail::encode_query_param(cursor) + "&wait=" + std::to_string(EVENTS_WAIT);
	}
	const auto result = events_->Get(path);
	const Json answer = result && result->status == 200 ? parse(result->body) : Json();
	const std::string next = stringAt(answer, "cursor");
	if (next.empty())
	{
		setConnected(false, describe(result));
		return false;
	}
	const auto events = answer.find("events");
	if (events != answer.end() && events->is_array())
	{
		for (const Json& event : *events)
		{
			if (stringAt(event, "type") == "ban")
			{
				add(readBan(event));
			}
		}
	}
	// Bans may have been missed, so the node is asked about everybody. The
	// cursor stays as it was until this has worked.
	const auto reset = answer.find("reset");
	const bool isReset = reset != answer.end() && reset->is_boolean() && reset->get<bool>();
	if ((cursor.empty() || isReset) && !checkPresent())
	{
		cursor.clear();
		return false;
	}
	cursor = next;
	setConnected(true);
	reportGone();
	return true;
}

bool Node::checkPresent()
{
	std::vector<std::string> players;
	{
		std::lock_guard lock(mutex_);
		players.assign(present_.begin(), present_.end());
	}
	for (size_t start = 0; start < players.size(); start += CHECKED_TOGETHER)
	{
		const size_t end = std::min(start + CHECKED_TOGETHER, players.size());
		const std::vector<std::string> some(players.begin() + start, players.begin() + end);
		const auto result = events_->Post("/local/v1/players/check", Json { { "players", some } }.dump(), JSON_TYPE);
		const Json answer = result && result->status == 200 ? parse(result->body) : Json();
		const auto banned = answer.is_object() ? answer.find("banned") : answer.end();
		if (banned == answer.end() || !banned->is_array())
		{
			setConnected(false, describe(result));
			return false;
		}
		for (const Json& ban : *banned)
		{
			if (ban.is_object())
			{
				add(readBan(ban));
			}
		}
	}
	return true;
}

/// Only for the list of players at the node, so that it does not matter if a
/// request fails.
void Node::reportGone()
{
	std::unique_lock lock(mutex_);
	const auto gone = std::exchange(gone_, {});
	lock.unlock();
	for (const std::string& player : gone)
	{
		lock.lock();
		const bool isBack = present_.count(player) != 0;
		lock.unlock();
		if (!isBack)
		{
			events_->Post("/local/v1/session/end", Json { { "player", player } }.dump(), JSON_TYPE);
		}
	}
}

void Node::add(Ban ban)
{
	// Also if the player is not present, because their token may be on its way
	// through `admit` at this moment.
	std::lock_guard lock(mutex_);
	bans_.push_back(std::move(ban));
}

void Node::setConnected(bool connected, const std::string& problem)
{
	std::lock_guard lock(mutex_);
	if (isStopping_)
	{
		return;
	}
	if (connected && !isConnected_)
	{
		notes_.push_back({ false, "Connected to the Crustline node." });
	}
	else if (!connected && problem != lastProblem_)
	{
		notes_.push_back({ true, "No connection to the Crustline node, so nobody can sign in: " + problem });
	}
	isConnected_ = connected;
	lastProblem_ = problem;
}

}
