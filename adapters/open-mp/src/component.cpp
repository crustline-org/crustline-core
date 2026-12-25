// Lets players sign in to an open.mp server with their Crustline identity.
//
// The Crustline client starts the game with a token in place of the nickname.
// The component exchanges the token at the node and gives the player their real
// nickname before anybody else sees them. A ban in the owner panel of the node
// removes the player from the game.

#include <memory>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <variant>

#include <Server/Components/Pawn/pawn.hpp>
#include <sdk.hpp>

#include "node.hpp"

using namespace Impl;

namespace
{

const Colour NOTICE = Colour::FromRGBA(0xFF6347FF);
/// The longest line that the game shows.
constexpr size_t MAX_LINE = 144;

/// The game shows the code page of the player's system. Cyrillic letters and
/// ASCII are kept, others become question marks.
std::string toCyrillicCodePage(const std::string& text)
{
	std::string line;
	for (size_t index = 0; index < text.size(); ++index)
	{
		const unsigned char first = text[index];
		if (first < 0x80)
		{
			line += char(first);
			continue;
		}
		unsigned letter = first & (first < 0xE0 ? 0x1F : first < 0xF0 ? 0x0F : 0x07);
		while (index + 1 < text.size() && (text[index + 1] & 0xC0) == 0x80)
		{
			letter = letter << 6 | (text[++index] & 0x3F);
		}
		if (letter >= 0x410 && letter <= 0x44F)
		{
			line += char(letter - 0x410 + 0xC0);
		}
		else
		{
			line += letter == 0x401 ? char(0xA8) : letter == 0x451 ? char(0xB8) : '?';
		}
	}
	return line;
}

std::string describe(const crustline::Ban& ban)
{
	std::string text = "You are banned from this server";
	if (!ban.reason.empty())
	{
		text += ": " + toCyrillicCodePage(ban.reason);
	}
	return text.substr(0, MAX_LINE);
}

class CrustlineComponent final
	: public IComponent,
	  public PlayerConnectEventHandler,
	  public CoreEventHandler,
	  public PawnEventHandler
{
public:
	PROVIDE_UID(0x8f0d6a1c5b7e42d3);

	StringView componentName() const override { return "Crustline"; }

	SemanticVersion componentVersion() const override { return SemanticVersion(0, 1, 0, 0); }

	void provideConfiguration(ILogger&, IEarlyConfig& config, bool defaults) override
	{
		const auto isMissing = [&](StringView key)
		{
			return defaults || config.getType(key) == ConfigOptionType_None;
		};
		if (isMissing("crustline.node"))
		{
			config.setString("crustline.node", "127.0.0.1:7444");
		}
		if (isMissing("crustline.token"))
		{
			config.setString("crustline.token", "");
		}
		if (isMissing("crustline.required"))
		{
			config.setBool("crustline.required", false);
		}
	}

	void onLoad(ICore* core) override
	{
		core_ = core;
		// First of all, so that nobody else sees the token.
		core->getPlayers().getPlayerConnectDispatcher().addEventHandler(this, EventPriority_Highest);
		core->getEventDispatcher().addEventHandler(this);

		IConfig& config = core->getConfig();
		const bool* required = config.getBool("crustline.required");
		isRequired_ = required && *required;
		const std::string address(config.getString("crustline.node"));
		const std::string token(config.getString("crustline.token"));
		if (token.empty())
		{
			core->logLn(LogLevel::Warning, "[crustline] Nobody can sign in, because crustline.token is not set. The command `crustd adapter add open-mp` prints a token.");
			return;
		}
		const auto settings = crustline::parseSettings(address, token);
		if (!settings)
		{
			core->logLn(LogLevel::Error, "[crustline] Nobody can sign in, because crustline.node is not an address of this machine such as 127.0.0.1:7444.");
			return;
		}
		node_ = std::make_unique<crustline::Node>(*settings);
	}

	void onInit(IComponentList* components) override
	{
		pawn_ = components->queryComponent<IPawnComponent>();
		if (pawn_)
		{
			pawn_->getEventDispatcher().addEventHandler(this);
		}
	}

	void onFree(IComponent* component) override
	{
		if (component == pawn_)
		{
			pawn_ = nullptr;
		}
	}

	void free() override { delete this; }

	/// Players stay connected when the game mode restarts.
	void reset() override { }

	~CrustlineComponent()
	{
		if (pawn_)
		{
			pawn_->getEventDispatcher().removeEventHandler(this);
		}
		if (core_)
		{
			core_->getPlayers().getPlayerConnectDispatcher().removeEventHandler(this);
			core_->getEventDispatcher().removeEventHandler(this);
		}
	}

	void onIncomingConnection(IPlayer& player, StringView, unsigned short) override
	{
		if (player.isBot())
		{
			return;
		}
		const std::string token(player.getName());
		if (!crustline::isToken(token))
		{
			if (isRequired_)
			{
				refuse(player, "This server is only for players who start the game with Crustline.");
			}
			return;
		}
		const auto result = node_ ? node_->admit(token) : crustline::Refusal::Unavailable;
		if (const auto* admission = std::get_if<crustline::Admission>(&result))
		{
			welcome(player, *admission);
		}
		else if (const auto* ban = std::get_if<crustline::Ban>(&result))
		{
			refuse(player, describe(*ban));
		}
		else if (std::get<crustline::Refusal>(result) == crustline::Refusal::Token)
		{
			refuse(player, "Your sign-in is too old or was already used. Start the game with Crustline again.");
		}
		else
		{
			refuse(player, "This server cannot check Crustline sign-ins at the moment. Try again later.");
		}
	}

	void onPlayerClientInit(IPlayer& player) override
	{
		if (keys_.count(player.getID()) != 0)
		{
			unnamed_.insert(player.getID());
		}
	}

	void onPlayerDisconnect(IPlayer& player, PeerDisconnectReason) override
	{
		const auto entry = keys_.find(player.getID());
		if (entry != keys_.end())
		{
			node_->forget(entry->second);
			keys_.erase(entry);
		}
		unnamed_.erase(player.getID());
	}

	void onTick(Microseconds, TimePoint) override
	{
		// The game of the player learns its own name only after the start.
		for (const int id : std::exchange(unnamed_, {}))
		{
			if (IPlayer* player = core_->getPlayers().get(id))
			{
				player->setName(String(player->getName()));
			}
		}
		if (!node_)
		{
			return;
		}
		for (const crustline::Note& note : node_->takeNotes())
		{
			core_->logLnU8(note.isProblem ? LogLevel::Warning : LogLevel::Message, "[crustline] %s", note.text.c_str());
		}
		for (const crustline::Ban& ban : node_->takeBans())
		{
			remove(ban);
		}
	}

	void onAmxLoad(IPawnScript& script) override;
	void onAmxUnload(IPawnScript&) override { }

	/// The key of a player who has signed in, or null.
	const std::string* keyOf(int player) const
	{
		const auto entry = keys_.find(player);
		return entry == keys_.end() ? nullptr : &entry->second;
	}

	IPawnScript* script(AMX* amx) const { return pawn_ ? pawn_->getScript(amx) : nullptr; }

private:
	void welcome(IPlayer& player, const crustline::Admission& admission)
	{
		for (const auto& [_, key] : keys_)
		{
			if (key == admission.player)
			{
				// Not forgotten at the node, because the other one still plays.
				refuse(player, "You are already in the game. Wait a few seconds and start it with Crustline again.");
				return;
			}
		}
		std::string name = admission.nickname;
		if (name.empty())
		{
			name = "Player_" + admission.player.substr(0, 8);
		}
		const EPlayerNameStatus status = player.setName(name);
		if (status != EPlayerNameStatus::Updated)
		{
			node_->forget(admission.player);
			refuse(player, status == EPlayerNameStatus::Taken ? "Somebody with your nickname is already here. Choose another one in Crustline." : "This server does not accept your nickname. Choose another one in Crustline.");
			return;
		}
		keys_[player.getID()] = admission.player;
		core_->logLn(LogLevel::Message, "[crustline] %s signed in as %s", name.c_str(), admission.player.c_str());
	}

	void refuse(IPlayer& player, const std::string& reason)
	{
		player.sendClientMessage(NOTICE, reason);
		player.kick();
	}

	void remove(const crustline::Ban& ban)
	{
		for (const auto& [id, key] : keys_)
		{
			IPlayer* player = key == ban.player ? core_->getPlayers().get(id) : nullptr;
			if (player)
			{
				const StringView name = player->getName();
				core_->logLn(LogLevel::Message, "[crustline] %.*s was banned and leaves the game", PRINT_VIEW(name));
				refuse(*player, describe(ban));
			}
		}
	}

	ICore* core_ = nullptr;
	IPawnComponent* pawn_ = nullptr;
	std::unique_ptr<crustline::Node> node_;
	bool isRequired_ = false;
	/// Players who have signed in, by their number in the game.
	std::unordered_map<int, std::string> keys_;
	/// Players whose own game does not know their nickname yet.
	std::unordered_set<int> unnamed_;
};

CrustlineComponent* component = nullptr;

/// native bool:Crustline_IsSignedIn(playerid);
cell AMX_NATIVE_CALL isSignedIn(AMX*, const cell* params)
{
	return params[0] >= cell(sizeof(cell)) && component && component->keyOf(params[1]);
}

/// native bool:Crustline_GetKey(playerid, key[], size = sizeof key);
cell AMX_NATIVE_CALL getKey(AMX* amx, const cell* params)
{
	if (params[0] < cell(3 * sizeof(cell)) || !component)
	{
		return false;
	}
	const std::string* key = component->keyOf(params[1]);
	IPawnScript* script = component->script(amx);
	cell* output = nullptr;
	// A part of the key would be mistaken for another player.
	if (!key || !script || params[3] <= cell(key->size()) || script->GetAddr(params[2], &output) != AMX_ERR_NONE)
	{
		return false;
	}
	return script->SetString(output, *key, false, false, size_t(params[3])) == AMX_ERR_NONE;
}

void CrustlineComponent::onAmxLoad(IPawnScript& script)
{
	script.Register("Crustline_IsSignedIn", &isSignedIn);
	script.Register("Crustline_GetKey", &getKey);
}

}

COMPONENT_ENTRY_POINT()
{
	component = new CrustlineComponent();
	return component;
}
