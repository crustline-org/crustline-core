// The languages of the owner panel besides English. Each entry is the English
// text and its translation. `{0}` stands for a value that is filled in.
//
// The second part holds what the node writes: the texts of its checks. The page
// recognizes them by their English wording, so a text that changes in the node
// stays English here until its entry follows.

export const NAMES = { en: 'English', ru: 'Русский' };

const ru = {
  // Frame and sign-in
  'Language': 'Язык',
  'Panel': 'Панель',
  'Open your panel': 'Откройте панель',
  'The panel opens with a one-time code. Run this on the machine of your server:':
    'Панель открывается одноразовым кодом. Выполните на машине своего сервера:',
  'Code': 'Код',
  'Open panel': 'Открыть панель',
  'Skip to content': 'К содержимому',
  'Sign out': 'Выйти',
  'Unnamed server': 'Сервер без названия',
  'No connection': 'Нет связи',
  'This code is wrong, used or too old.': 'Код неверный, уже использован или устарел.',
  'The node does not answer. Is crustd running?': 'Узел не отвечает. Запущен ли crustd?',
  'the node answered {0}': 'узел ответил {0}',
  'less than a minute': 'меньше минуты',
  '{0} min': '{0} мин',
  '{0} h': '{0} ч',
  '{0} days': '{0} дн.',
  '{0} copied': 'Скопировано: {0}',
  'The browser did not allow copying': 'Браузер не разрешил копирование',
  'Copy': 'Копировать',
  'Previous': 'Назад',
  'Next': 'Дальше',
  'None': 'Нет',
  'Unknown': 'Неизвестно',

  // Overview
  'Overview': 'Обзор',
  'The node has been running for {0}.': 'Узел работает {0}.',
  'Players online': 'Игроков онлайн',
  'Hubs showing your server': 'Хабов показывают сервер',
  'Players who signed in': 'Игроков входило',
  'Active bans': 'Действующих банов',
  'Hubs': 'Хабы',
  'The node publishes to no Hub.': 'Узел не публикует сервер ни на одном хабе.',
  'Checks': 'Проверки',
  'Check again': 'Проверить ещё раз',
  'Open settings': 'Открыть настройки',
  'Your server in the list': 'Ваш сервер в списке',
  'Change': 'Изменить',
  'Waiting': 'Ожидание',
  'Listed': 'В списке',
  'No answer': 'Нет ответа',
  'Not listed': 'Не в списке',
  'Has not answered for the first time yet.': 'Ещё ни разу не ответил.',
  'Confirmed {0} ago.': 'Подтверждено {0} назад.',
  'Still shows your server for {0}.': 'Будет показывать ваш сервер ещё {0}.',
  'Failing for {0}.': 'Не отвечает уже {0}.',
  'The server is withdrawn from this Hub.': 'Сервер снят с этого хаба.',
  'Found by the node.': 'Найден узлом.',
  'Private': 'Скрытый',
  'No relay': 'Нет ретранслятора',
  'Game does not answer': 'Игра не отвечает',
  'Hubs do not answer': 'Хабы не отвечают',
  'Starting': 'Запускается',
  'Server list': 'Список серверов',
  'Public address': 'Публичный адрес',

  // Players and bans
  'Players': 'Игроки',
  'Everyone who has signed in to this server with Crustline.':
    'Все, кто входил на этот сервер через Crustline.',
  'Find by nickname or start of the key': 'Поиск по нику или началу ключа',
  'Nickname or start of the key': 'Ник или начало ключа',
  'Nickname': 'Ник',
  'Player key': 'Ключ игрока',
  'First sign-in': 'Первый вход',
  'Last sign-in': 'Последний вход',
  'Access': 'Доступ',
  'Allowed': 'Допущен',
  'Banned': 'Забанен',
  'Banned until ': 'Забанен до ',
  'Ban': 'Забанить',
  'Lift ban': 'Снять бан',
  'Ban of {0} lifted': 'Бан {0} снят',
  '{0} is banned': 'Игрок {0} забанен',
  'No player found': 'Игрок не найден',
  'No nickname contains {0}, and no key begins with it.':
    'Нет ника, в котором есть «{0}», и ключа, который так начинается.',
  'Nobody has signed in yet': 'Пока никто не входил',
  'Players appear here after their first sign-in.': 'Игроки появляются здесь после первого входа.',
  'Bans': 'Баны',
  'Bans apply only to this server. Ended bans stay here as history.':
    'Баны действуют только на этом сервере. Истёкшие остаются здесь как история.',
  'No bans': 'Банов нет',
  'To ban somebody, find them under Players.':
    'Чтобы забанить игрока, найдите его в разделе «Игроки».',
  'Reason': 'Причина',
  'Ends': 'Истекает',
  'State': 'Состояние',
  'Active': 'Действует',
  'Lifted': 'Снят',
  'Ended': 'Истёк',
  'No reason given': 'Причина не указана',
  'Until lifted': 'Пока не снимут',
  'Ban this player': 'Забанить этого игрока',
  'The player sees it when they try to sign in.': 'Игрок увидит её при попытке войти.',
  'Length': 'Срок',
  '1 day': '1 день',
  '7 days': '7 дней',
  '30 days': '30 дней',
  'Until I lift it': 'Пока не сниму',
  'Cancel': 'Отмена',
  'Ban player': 'Забанить',

  // Node
  'Node': 'Узел',
  'How crustd on this machine is set up.': 'Как настроен crustd на этой машине.',
  'Server': 'Сервер',
  'Name': 'Название',
  'Unknown until the game answers': 'Неизвестно, пока игра не ответит',
  'Game': 'Игра',
  'Game address': 'Адрес игры',
  'Sign-in address': 'Адрес входа',
  'Visibility': 'Видимость',
  'Public. Anyone can see the server and its address.': 'Открытый. Сервер и его адрес видят все.',
  'Private. No Hub is told about the server.': 'Скрытый. Ни один хаб о сервере не знает.',
  'Protected. Anyone can see the server, but only the address of its relays.':
    'Защищённый. Сервер видят все, но только с адресом его ретрансляторов.',
  'Relay': 'Ретранслятор',
  'Open, {0} ms there and back.': 'Открыт, {0} мс туда и обратно.',
  'Connecting.': 'Подключается.',
  'Not reached: {0}': 'Недоступен: {0}',
  'Program': 'Программа',
  'Version': 'Версия',
  'Running since': 'Работает с',
  'Sign-in methods': 'Способы входа',
  'Crustline key': 'Ключ Crustline',
  'Panel access': 'Доступ к панели',
  'This machine only': 'Только с этой машины',

  // Settings
  'Settings': 'Настройки',
  'This node was started with command line options. Change them there.':
    'Этот узел запущен с параметрами командной строки. Меняйте их там.',
  'Only an installed node keeps its settings in a file.':
    'Только установленный узел хранит настройки в файле.',
  'Nothing to change here': 'Здесь менять нечего',
  'The node restarts to apply them. Your game keeps running, but nobody can sign in for a moment.':
    'Чтобы применить их, узел перезапустится. Игра продолжит работать, но войти какое-то время будет нельзя.',
  'Server name': 'Название сервера',
  'Leave it empty for the name that the game gives, if the node asks the game.':
    'Оставьте пустым, чтобы взять название из игры, если узел её опрашивает.',
  'Such as org.example.game.': 'Например, org.example.game.',
  'Player slots': 'Мест для игроков',
  'Used only if the node cannot ask the game.':
    'Используется, только если узел не может опросить игру.',
  'Query address': 'Адрес опроса',
  'For open.mp and SA-MP: where the node asks for the name and the players.':
    'Для open.mp и SA-MP: где узел узнаёт название и число игроков.',
  'Encoding of the name': 'Кодировка названия',
  'If letters look wrong, choose the one of your game server.':
    'Если буквы выглядят неправильно, выберите кодировку своего сервера.',
  'Western European': 'Западноевропейская',
  'Cyrillic': 'Кириллица',
  'Central European': 'Центральноевропейская',
  'Turkish': 'Турецкая',
  'Public address and UDP port of the game. If the server is protected, where this machine reaches the game.':
    'Публичный адрес и UDP-порт игры. Для защищённого сервера: где эта машина достаёт игру.',
  'Only if it is not on the host of the game address.':
    'Только если он не на том же хосте, что адрес игры.',
  'Public.': 'Открытый.',
  'Hubs show the server and its address to everybody.': 'Хабы показывают сервер и его адрес всем.',
  'Protected.': 'Защищённый.',
  'Hubs show the server with the address of a relay. Players connect through it.':
    'Хабы показывают сервер с адресом ретранслятора. Игроки подключаются через него.',
  'Private.': 'Скрытый.',
  'No Hub is told anything.': 'Хабам ничего не сообщается.',
  'Once published, the address of your server stays known, even if you make it private again.':
    'После публикации адрес сервера останется известным, даже если снова сделать его скрытым.',
  'Your address has been public, so others may have saved it. To hide the server, get a new address from your hosting provider. Enter as game address where this machine reaches the game, such as 127.0.0.1:7777, and let the game listen only there.':
    'Ваш адрес был открытым, и его могли сохранить. Чтобы спрятать сервер, получите новый адрес у хостинг-провайдера. В поле «Адрес игры» укажите, где эта машина достаёт игру, например 127.0.0.1:7777, и пусть игра слушает только там.',
  'One address per line, such as https://hub.example:8443#HUBID.':
    'По одному адресу в строке, например https://hub.example:8443#HUBID.',
  'Relays': 'Ретрансляторы',
  'Only for a protected server. One address per line, such as relay.example:7445#RELAYID. The relay shows its address when it starts. Whoever runs it knows the address of your server.':
    'Только для защищённого сервера. По одному адресу в строке, например relay.example:7445#RELAYID. Ретранслятор показывает свой адрес при запуске. Тот, кто его держит, знает адрес вашего сервера.',
  'Save and restart node': 'Сохранить и перезапустить узел',
  'Saved. The node is restarting.': 'Сохранено. Узел перезапускается.',
  'The node runs with the new settings': 'Узел работает с новыми настройками',
  'The settings are saved, but the node has not come back. Its log says why.':
    'Настройки сохранены, но узел не вернулся. Причина в его журнале.',

  // Updates
  'Updates': 'Обновления',
  'New versions of the node. Your game keeps running while one is installed.':
    'Новые версии узла. Пока версия ставится, игра продолжает работать.',
  'This node runs version {0}.': 'На этом узле версия {0}.',
  'This node does not update itself': 'Этот узел не обновляется сам',
  'The installer does not manage the versions of this node. In a container, replace the image.':
    'Установщик не управляет версиями этого узла. В контейнере замените образ.',
  'Regular': 'Обычная',
  'Mandatory': 'Обязательная',
  'Critical': 'Критическая',
  'It waits for you.': 'Ждёт вас.',
  'It is installed by itself after ': 'Установится сама после ',
  'It is installed by itself during {0}.': 'Установится сама в промежутке {0}.',
  'It is installed when no more players are online than you allow.':
    'Установится, когда игроков онлайн станет не больше, чем вы разрешили.',
  'It is installed soon. The node was stopped at the last look.':
    'Скоро установится. При последней проверке узел был остановлен.',
  'It is being installed.': 'Устанавливается.',
  'It is important, so it is installed in any case after ':
    'Она важная, поэтому в любом случае установится после ',
  '{0} was replaced by {1}, ': 'Версия {0} заменена на {1}, ',
  '{0} did not work, so {1} came back, ': 'Версия {0} не заработала, поэтому вернулась {1}, ',
  'Installed version': 'Установленная версия',
  'Newer version': 'Новая версия',
  'Last look': 'Последняя проверка',
  'None yet': 'Ещё не было',
  'Last change': 'Последняя замена',
  'Install it now': 'Установить сейчас',
  'Run this on the machine of your server:': 'Выполните на машине своего сервера:',
  'Command': 'Команда',
  'When to install regular versions': 'Когда ставить обычные версии',
  'By themselves.': 'Сами.',
  'After some days, at the best moment.': 'Через несколько дней, в лучшее время.',
  'Only by me.': 'Только мной.',
  'The panel tells you about new versions.': 'Панель сообщит о новых версиях.',
  'Important versions are always installed by themselves. One that closes a security hole waits for the players, but at most a day. One that keeps servers compatible waits for the hours and the players, but at most a week.':
    'Важные версии всегда ставятся сами. Та, что закрывает уязвимость, ждёт игроков, но не дольше суток. Та, что сохраняет совместимость серверов, ждёт нужных часов и игроков, но не дольше недели.',
  'The best moment for an update': 'Лучшее время для обновления',
  'From': 'С',
  'Until': 'До',
  'Time of the server. The same time twice means the whole day.':
    'Время сервера. Одинаковое время дважды означает весь день.',
  'Days before a regular version': 'Дней до установки обычной версии',
  'Others notice mistakes in it first.': 'За это время ошибки в ней заметят другие.',
  'With players online': 'Когда игроки онлайн',
  'Only while nobody plays': 'Только когда никто не играет',
  'While fewer play than': 'Пока играет меньше чем',
  'However many play': 'Сколько бы ни играло',
  'Only new sign-ins stop, for some seconds.': 'Прерываются только новые входы, на несколько секунд.',
  'The node cannot see players of your game. Only the last choice lets it install regular versions.':
    'Узел не видит игроков вашей игры. Обычные версии он сможет ставить только при последнем варианте.',
  'Number of players': 'Число игроков',
  'Save': 'Сохранить',
  'Saved. It applies from the next look, within half an hour.':
    'Сохранено. Начнёт действовать со следующей проверки, в течение получаса.',
};

const ruFromNode = {
  'Your server is private. No Hub is told about it.': 'Ваш сервер скрытый. Ни один хаб о нём не знает.',
  '{0} of {1} relays forward players. They do not see your address.':
    '{0} из {1} ретрансляторов передают игроков. Игроки не видят ваш адрес.',
  'Only {0} of {1} relays can be reached. Players use what is left.':
    'Доступны только {0} из {1} ретрансляторов. Игроки пользуются оставшимися.',
  'The node is contacting the relays for the first time.': 'Узел впервые связывается с ретрансляторами.',
  'No relay can be reached, so nobody can join. The node keeps trying, and does not show your address instead.':
    'Ни один ретранслятор недоступен, поэтому никто не может войти. Узел продолжает попытки и не показывает вместо них ваш адрес.',
  'Your server has no Hub to publish to, so no list shows it.':
    'У сервера нет хабов для публикации, поэтому его нет ни в одном списке.',
  'The Hubs show your server again as soon as the game answers.':
    'Хабы снова покажут сервер, как только игра ответит.',
  '{0} of {1} Hubs show your server.': '{0} из {1} хабов показывают ваш сервер.',
  'The node is contacting the Hubs for the first time.': 'Узел впервые связывается с хабами.',
  '{0} of {1} Hubs answer and show your server. Players who use the others may not find it.':
    '{0} из {1} хабов отвечают и показывают ваш сервер. Игроки, которые пользуются остальными, могут его не найти.',
  'No Hub shows your server. New players cannot find it. Check the internet connection of this machine and the addresses of the Hubs.':
    'Ни один хаб не показывает ваш сервер. Новые игроки его не найдут. Проверьте интернет на этой машине и адреса хабов.',
  'The node does not ask the game, so the number of players is unknown. For open.mp and SA-MP, enter the query address in the settings.':
    'Узел не опрашивает игру, поэтому число игроков неизвестно. Для open.mp и SA-MP укажите адрес опроса в настройках.',
  'The game tells the node about its players.': 'Игра сообщает узлу о своих игроках.',
  'The game answers at {0}.': 'Игра отвечает по адресу {0}.',
  'The game no longer tells the node about its players. Check that it runs. Hubs show a public server only while its game does.':
    'Игра перестала сообщать узлу об игроках. Проверьте, что она запущена. Хабы показывают открытый сервер, только пока игра работает.',
  'The game does not answer at {0}. Check that it runs and allows queries. Hubs show a public server only while its game answers.':
    'Игра не отвечает по адресу {0}. Проверьте, что она запущена и разрешает опрос. Хабы показывают открытый сервер, только пока игра отвечает.',
  'Your server announces {0}, which exists only in a local network. Players on the internet cannot connect to it.':
    'Сервер объявляет адрес {0}, который существует только в локальной сети. Игроки из интернета к нему не подключатся.',
  'The announced addresses are public. No Hub has checked yet whether a firewall blocks them.':
    'Объявленные адреса публичные. Хабы ещё не проверяли, не закрывает ли их файрвол.',
  'Players can sign in at {0}. {1} of {2} Hubs reached it from outside. They cannot check the port of the game itself.':
    'Игроки могут войти по адресу {0}. {1} из {2} хабов достучались до него снаружи. Порт самой игры они проверить не могут.',
  '{0} of {1} Hubs reached {2} from outside. Some players may be unable to sign in.':
    '{0} из {1} хабов достучались до {2} снаружи. Часть игроков, возможно, не сможет войти.',
  'Players cannot sign in through the relay at {0}. Whoever runs it has to open its TCP and UDP ports in the firewall of that machine and of its hosting provider.':
    'Игроки не могут войти через ретранслятор {0}. Тот, кто его держит, должен открыть его TCP- и UDP-порты в файрволе той машины и её хостинг-провайдера.',
  // The second value is one of the four reasons below.
  'Players cannot sign in at {0}. {1} The Hubs see this machine at {2}, so the announced address may be wrong.':
    'Игроки не могут войти по адресу {0}. {1} Хабы видят эту машину по адресу {2}, так что объявленный адрес может быть неверным.',
  'Players cannot sign in at {0}. {1}': 'Игроки не могут войти по адресу {0}. {1}',
  'The machine there refuses connections. Check that the port is forwarded to this machine and that the node listens on it.':
    'Машина по этому адресу отклоняет подключения. Проверьте, что порт проброшен на эту машину и что узел его слушает.',
  'Another program answers there. Forward the port to the node, or choose another port.':
    'Там отвечает другая программа. Пробросьте порт на узел или выберите другой порт.',
  'Another Crustline server answers there. Check the address and where the port is forwarded to.':
    'Там отвечает другой сервер Crustline. Проверьте адрес и куда проброшен порт.',
  'Open this TCP port in the firewall of the machine and of the hosting provider. Behind a router, also forward it to this machine.':
    'Откройте этот TCP-порт в файрволе машины и хостинг-провайдера. За роутером ещё и пробросьте его на эту машину.',
  'You have not chosen when updates are installed, so only important ones are installed by themselves.':
    'Вы не выбрали, когда ставить обновления, поэтому сами ставятся только важные.',
  'The last look for updates has failed: {0}': 'Последняя проверка обновлений не удалась: {0}',
  'The node cannot see whether somebody plays, so only important updates are installed by themselves. Allow updates while players are online to change this.':
    'Узел не видит, играет ли кто-то, поэтому сами ставятся только важные обновления. Чтобы это изменить, разрешите обновления при игроках онлайн.',
  'Nobody has looked for updates yet. The system does it about every half hour.':
    'Обновления ещё не проверялись. Система делает это примерно раз в полчаса.',
  'Nobody has looked for updates for more than a day. Try it yourself with crustline-setup update --check.':
    'Обновления не проверялись больше суток. Проверьте сами: crustline-setup update --check.',
  'Version {0} is installed by itself, as you chose.': 'Версия {0} установится сама, как вы выбрали.',
  'There is no newer version.': 'Новее версии нет.',
  'The state of updates cannot be read: {0}': 'Не удалось прочитать состояние обновлений: {0}',
};

export const TEXTS = { ru };
export const FROM_NODE = { ru: ruFromNode };
