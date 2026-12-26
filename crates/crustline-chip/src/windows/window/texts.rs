//! What the window says, in the languages of the launcher.

pub struct Texts {
    pub window: &'static str,
    pub close: &'static str,
    pub back: &'static str,
    pub again: &'static str,

    pub wait_title: &'static str,
    pub wait_service: &'static str,
    pub wait_offer: &'static str,

    pub nothing_title: &'static str,
    pub nothing_text: &'static str,
    pub create: &'static str,
    pub enter: &'static str,

    pub offer_title: &'static str,
    pub offer_text: &'static str,
    pub accept: &'static str,

    pub player_title: &'static str,
    pub player_text: &'static str,
    pub show: &'static str,
    pub remove: &'static str,

    pub words_title: &'static str,
    pub words_text: &'static str,
    pub saved: &'static str,

    pub enter_title: &'static str,
    pub enter_text: &'static str,
    /// Stands before the number of words.
    pub count: &'static str,
    pub restore: &'static str,
    pub wrong_words: &'static str,

    pub remove_title: &'static str,
    pub remove_text: &'static str,

    pub failed_title: &'static str,
}

impl Texts {
    /// `language` is a code such as `ru` or `pt-BR`.
    pub fn of(language: Option<&str>) -> &'static Self {
        let main = language.and_then(|code| code.split('-').next());
        match main {
            Some(code) if code.eq_ignore_ascii_case("ru") => &RUSSIAN,
            _ => &ENGLISH,
        }
    }
}

const ENGLISH: Texts = Texts {
    window: "Crustline player",
    close: "Close",
    back: "Back",
    again: "Try again",
    wait_title: "One moment…",
    wait_service: "The Crustline service is being installed. It keeps the key of your player away from other programs.",
    wait_offer: "Waiting for the player from your launcher.",
    nothing_title: "There is no player on this computer yet",
    nothing_text: "If you are new, create one. If you have played on another computer, bring your player here with its 24 words.",
    create: "Create a player",
    enter: "I have 24 words",
    offer_title: "Move your player here",
    offer_text: "Your launcher has kept the key of your player itself. The Crustline service will keep it from now on, where launchers and games cannot read it. Your accounts on servers stay the same.\n\nGo on only if you have played with this launcher before. If you are new, close this window: nobody should bring you a player that they made.",
    accept: "Move the player",
    player_title: "Your player is on this computer",
    player_text: "The Crustline service keeps its key. To play on another computer, or after a loss of this one, you need the 24 words. Write them down on paper.",
    show: "Show the 24 words",
    remove: "Remove the player",
    words_title: "Your 24 words",
    words_text: "Write them down on paper, in this order. Whoever has them can play as you, so show them to nobody. No launcher, game or server ever needs them: enter them only in this window, after Windows has asked for your permission.",
    saved: "I have written them down",
    enter_title: "Enter your 24 words",
    enter_text: "In their order, with spaces between them.",
    count: "Words:",
    restore: "Bring the player back",
    wrong_words: "These are not the right words. Check their spelling and order.",
    remove_title: "Remove the player from this computer?",
    remove_text: "Only the 24 words can bring it back. Without them, you lose your accounts on all servers.",
    failed_title: "That did not work",
};

const RUSSIAN: Texts = Texts {
    window: "Игрок Crustline",
    close: "Закрыть",
    back: "Назад",
    again: "Ещё раз",
    wait_title: "Подождите…",
    wait_service: "Ставим службу Crustline. Она хранит ключ вашего игрока отдельно от других программ.",
    wait_offer: "Ждём игрока из лаунчера.",
    nothing_title: "На этом компьютере ещё нет игрока",
    nothing_text: "Если вы здесь впервые, создайте игрока. Если уже играли на другом компьютере, перенесите своего с помощью 24 слов.",
    create: "Создать игрока",
    enter: "У меня есть 24 слова",
    offer_title: "Перенос вашего игрока",
    offer_text: "Раньше ключ игрока хранил сам лаунчер. Теперь его будет хранить служба Crustline, и лаунчеры с играми не смогут его прочитать. Ваши аккаунты на серверах останутся.\n\nПродолжайте, только если уже играли через этот лаунчер. Если вы здесь впервые, закройте окно: никто не должен приносить вам готового игрока.",
    accept: "Перенести игрока",
    player_title: "Ваш игрок на этом компьютере",
    player_text: "Его ключ хранит служба Crustline. Чтобы играть на другом компьютере или вернуть игрока после потери этого, нужны 24 слова. Запишите их на бумаге.",
    show: "Показать 24 слова",
    remove: "Удалить игрока",
    words_title: "Ваши 24 слова",
    words_text: "Запишите их на бумаге по порядку. Тот, у кого есть эти слова, может играть от вашего имени, поэтому никому их не показывайте. Они не нужны ни лаунчеру, ни игре, ни серверу. Вводите их только в этом окне, после запроса разрешения от Windows.",
    saved: "Слова записаны",
    enter_title: "Введите 24 слова",
    enter_text: "По порядку, через пробел.",
    count: "Слов:",
    restore: "Вернуть игрока",
    wrong_words: "Слова не подходят. Проверьте написание и порядок.",
    remove_title: "Удалить игрока с этого компьютера?",
    remove_text: "Вернуть его можно только с помощью 24 слов. Без них вы потеряете аккаунты на всех серверах.",
    failed_title: "Не получилось",
};
