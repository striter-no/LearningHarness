//! UI language.
//!
//! Russian literals are the source of truth throughout the codebase; `tr` maps them
//! to the current interface language (falling back to the input when there is no
//! entry). The language lives in an atomic, like the scale factors, so `tr` needs
//! no context and works from any thread-safe spot (rendering is single-threaded).

use std::sync::atomic::{AtomicU8, Ordering};

static LANG: AtomicU8 = AtomicU8::new(0); // 0 = ru, 1 = en

/// Set the interface language from a config code ("ru", "en").
pub fn set_lang(code: &str) {
    let v = if code.eq_ignore_ascii_case("en") { 1 } else { 0 };
    LANG.store(v, Ordering::Relaxed);
}

/// True when the interface language is English.
pub fn is_en() -> bool {
    LANG.load(Ordering::Relaxed) == 1
}

/// Translate a Russian UI string into the interface language.
pub fn tr(ru: &str) -> String {
    if !is_en() {
        return ru.to_string();
    }
    en(ru).unwrap_or(ru).to_string()
}

/// `tr` for templates: translates `ru` (with `{}` placeholders) and substitutes
/// the arguments in order.
pub fn trf(ru: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = tr(ru);
    for arg in args {
        if let Some(pos) = out.find("{}") {
            out.replace_range(pos..pos + 2, &arg.to_string());
        }
    }
    out
}

fn en(ru: &str) -> Option<&'static str> {
    Some(match ru {
        // Sidebar / rail / home
        "Новая тема" => "New topic",
        "Новая статья" => "New article",
        "ТЕМЫ" => "TOPICS",
        "СТАТЬИ" => "ARTICLES",
        "РЕЗУЛЬТАТЫ" => "RESULTS",
        "Поиск по темам" => "Search topics",
        "Поиск по статьям" => "Search articles",
        "Вики" => "Wiki",
        "Что хотите узнать?" => "What do you want to learn about?",
        "Введите интересующую Вас тему и на каком уровне её исследовать" => "Enter the topic you are interested in and the level to explore it at",
        "Создать статью" => "Create article",
        "Готовые статьи появятся в списке слева. Внутри статьи можно задать уточняющий вопрос — пояснение добавится в статью." =>
            "Finished articles appear in the sidebar. Inside an article you can ask a clarifying question — the explanation is added to the article.",
        "Статьи сохраняются в ~/.learningharness/wiki как Markdown — их можно открыть в Obsidian и экспортировать в PDF." =>
            "Articles are saved to ~/.learningharness/wiki as Markdown — you can open them in Obsidian and export to PDF.",
        "Системная тема" => "System theme",
        "Светлая тема" => "Light theme",
        "Тёмная тема" => "Dark theme",
        "Что хотите изучить?" => "What do you want to learn?",
        "Например: линейная алгебра для машинного обучения" => "e.g. linear algebra for machine learning",
        "Сначала добавьте провайдера с OpenAI-совместимым API и укажите модель." =>
            "First add a provider with an OpenAI-compatible API and pick a model.",
        "Настроить →" => "Settings →",
        "Начать" => "Start",
        "НЕДАВНИЕ ТЕМЫ" => "RECENT TOPICS",
        "Сессии сохраняются в ~/.learningharness/sessions как Markdown — их можно открыть в Obsidian." =>
            "Sessions are saved to ~/.learningharness/sessions as Markdown — you can open them in Obsidian.",
        "сегодня в {}" => "today at {}",
        "вчера" => "yesterday",
        "{} из {} узлов" => "{} of {} nodes",
        "обновлена {}" => "updated {}",
        "января" => "January",
        "февраля" => "February",
        "марта" => "March",
        "апреля" => "April",
        "мая" => "May",
        "июня" => "June",
        "июля" => "July",
        "августа" => "August",
        "сентября" => "September",
        "октября" => "October",
        "ноября" => "November",
        "декабря" => "December",

        // Session view
        "Напишите сообщение…" => "Type a message…",
        "Ваш ответ…" => "Your answer…",
        "Напишите решение и/или ответ…" => "Write the solution and/or answer…",
        "Скопировать" => "Copy",
        "Задать вопрос" => "Ask a question",
        "Вопрос по фрагменту" => "Question about the fragment",
        "Напишите вопрос по этому фрагменту…" => "Write a question about this fragment…",
        "Спросить" => "Ask",
        "Объясни этот фрагмент." => "Explain this fragment.",
        "Как вы к этому пришли? Рассуждения…" => "How did you arrive at it? Reasoning…",
        "Модель не настроена: добавьте провайдера в настройках." => "No model configured: add a provider in Settings.",
        "Ошибка запроса к модели: {}" => "Model request failed: {}",
        "Ошибка запроса. Повторная попытка {}/{}…" => "Request failed. Retrying {}/{}…",
        "Попробовать снова" => "Try again",
        "Задача отменена: {}" => "Task cancelled: {}",
        "Вопрос некорректен: {}" => "Invalid question: {}",
        "выбор направления (исследовательский чат)" => "choosing a direction (research chat)",
        "выбор направления" => "Choosing a direction",
        "Выбор направления" => "Choosing a direction",
        "Проверка текущих знаний" => "Knowledge check",
        "Составление плана" => "Planning",
        "Обучение" => "Study",
        "Экзамен" => "Exam",
        "Материал пройден" => "Material mastered",
        "{} / {} узлов" => "{} / {} nodes",
        "План" => "Plan",
        "Прервать экзамен" => "Abort exam",
        "Знает: " => "Knows: ",
        "Граница: " => "Boundary: ",
        "Вся лестница пройдена" => "Whole ladder completed",
        "Измеряется…" => "Measuring…",
        "ПЛАН" => "PLAN",
        "План появится после проверки знаний." => "The plan appears after the knowledge check.",
        "ГРАНИЦЫ ЗНАНИЙ" => "KNOWLEDGE BOUNDARIES",
        "Открыть папку сессии" => "Open session folder",
        "Вопрос на проверку знаний" => "Knowledge-check question",
        "Предскажите" => "Predict",
        "Проверка понимания" => "Comprehension check",
        "Вопрос экзамена" => "Exam question",
        "Практика" => "Practice",
        "Продолжить практику" => "Continue practice",
        "Начать практику" => "Start practice",
        "Начать экзамен" => "Start exam",
        "Решить ещё {} задач" => "Solve {} more tasks",
        "Режим практики: {} задач с подсказками" => "Practice mode: {} tasks with hints",
        "Начать экзамен: результаты и оценка в конце" => "Start exam: results and grading at the end",
        "Прервать экзамен и вернуться к обучению" => "Abort the exam and return to learning",
        "Рассуждения / решение" => "Reasoning / solution",
        "Ответ и решение" => "Answer and solution",
        "Ответ и решение: " => "Answer and solution: ",
        "Прикрепить фото или файл к решению" => "Attach a photo or file to the solution",
        "Прикрепить фото или файл" => "Attach a photo or file",
        "Вернуться позже" => "Return later",
        "Отложено" => "Postponed",
        "Время: {}" => "Time: {}",
        "{} с" => "{} s",
        "{} мин {} с" => "{} min {} s",
        "{} ч {} мин" => "{} h {} min",
        "Вопрос" => "Question",
        "Вопрос не удалось разобрать." => "The question could not be parsed.",
        "Не знаю" => "Don't know",
        "Верно" => "Correct",
        "Неверно" => "Wrong",
        "Ответ отправлен" => "Answer submitted",
        "Уверенность: {}%" => "Confidence: {}%",
        "Ответ: " => "Answer: ",
        "Рассуждение: " => "Reasoning: ",
        "Рассуждения:" => "Reasoning:",
        "Правильный ответ: " => "Correct answer: ",
        "Объяснение" => "Explanation",
        "Рассуждения" => "Reasoning",
        "Насколько вы уверены?" => "How confident are you?",
        "Ответить" => "Answer",
        "РЕЗУЛЬТАТ ЭКЗАМЕНА" => "EXAM REPORT",
        "{} из {} верно" => "{} of {} correct",
        "Стоп" => "Stop",
        "Enter — отправить · Shift+Enter — новая строка · микрофон — клик начать/остановить" =>
            "Enter — send · Shift+Enter — newline · mic — click to start/stop",
        "Enter — отправить · Shift+Enter — новая строка · микрофон — удерживать" =>
            "Enter — send · Shift+Enter — newline · mic — hold",
        "Экзамен завершён. Отчёт сохранён в папке сессии." => "Exam finished. The report is saved in the session folder.",
        "Повторить" => "Retry",
        "Думаю…" => "Thinking…",
        "завершено (свободный чат)" => "finished (free chat)",
        "Начать изучение" => "Start learning",
        "Исследовательский чат: обсудите с моделью, с чего начать. Направление выбрано — нажмите кнопку, чтобы перейти к обучению." =>
            "Research chat: discuss with the model where to start. Once a direction is chosen, press the button to start learning.",
        "Прикрепить PDF" => "Attach PDF",
        "Прикрепить файл" => "Attach file",
        "PDF добавлен: {} ({} символов). Модель может искать по нему инструментом search_sources." =>
            "PDF attached: {} ({} characters). The model can search it with the search_sources tool.",
        "Не удалось обработать PDF: {}" => "Failed to process the PDF: {}",
        "Не удалось обработать файл: {}" => "Failed to process the file: {}",
        "Обсудить выбор темы" => "Discuss the topic first",
        "Обсудить" => "Discuss",
        "Или, если не уверены —" => "Or, if you are unsure —",
        "обсудите выбор темы с LLM" => "discuss the topic choice with the LLM",
        "Выбор темы" => "Choosing a topic",
        "Удалить сессию?" => "Delete this session?",
        "Удалить статью?" => "Delete this article?",
        "«{}» и её файлы будут удалены безвозвратно." => "\"{}\" and its files will be deleted for good.",
        "Удалить" => "Delete",
        "Отмена" => "Cancel",
        "Изучаю тему в вебе…" => "Researching the web…",
        "Читаю страницу…" => "Reading the page…",
        "Ищу в материалах сессии…" => "Searching this session's materials…",
        "Ищу в изученном ранее…" => "Searching earlier sessions…",
        "Ошибка веб-поиска: {}" => "Web search failed: {}",
        "Ошибка чтения страницы: {}" => "Failed to read the page: {}",
        "Ошибка исследования: {}" => "Research failed: {}",
        "Статья" => "Article",
        "Статья готовится…" => "Article is being prepared…",
        "Не удалось подготовить статью: {}" => "Failed to prepare the article: {}",
        "Исследую тему и пишу статью…" => "Researching and writing the article…",
        "Уточняю статью…" => "Updating the article…",
        "Составляю план исследования…" => "Planning the research…",
        "Осмысливаю материалы и пишу статью…" => "Reviewing sources and writing the article…",
        "Собираю статью из найденных материалов…" => "Assembling the article from the collected sources…",
        "Обдумываю уточнение…" => "Thinking about the clarification…",
        "Формулирую пояснение к статье…" => "Writing the explanation for the article…",
        "Ищу в интернете: {}" => "Searching the web: {}",
        "Читаю страницу: {}" => "Reading the page: {}",
        "Ищу в изученных материалах: {}" => "Searching studied material: {}",
        "Рисую схему: {}" => "Drawing a diagram: {}",
        "Обновляю статью…" => "Updating the article…",
        "Объяснение и содержание статьи" => "Article explanation and contents",
        "Не удалось сохранить статью: {}" => "Failed to save the article: {}",
        "Ошибка генерации статьи: {}" => "Article generation failed: {}",
        "Ошибка уточнения: {}" => "Clarification failed: {}",
        "Спросите о непонятном месте — пояснение добавится в статью…" => "Ask about anything unclear — the explanation will be added to the article…",
        "Пояснение добавлено в статью." => "The explanation was added to the article.",
        "Статья ещё не сохранена." => "The article has not been saved yet.",
        "PDF сохранён: {}" => "PDF saved: {}",
        "Не удалось экспортировать PDF: {}" => "Failed to export PDF: {}",
        "Содержание" => "Contents",
        "Экспортировать статью в PDF" => "Export the article to PDF",
        "Переключить панель: содержание / объяснение" => "Switch panel: contents / explanation",
        "Задайте вопрос по статье или укажите, что осталось непонятным. Модель объяснит и добавит пояснение в статью." =>
            "Ask a question about the article or point out what is unclear. The model will explain and add the clarification to the article.",
        "ОБЪЯСНЕНИЕ" => "EXPLANATION",
        "СОДЕРЖАНИЕ" => "CONTENTS",
        "В статье пока нет заголовков." => "The article has no headings yet.",

        // Settings
        "Настройки" => "Settings",
        "Оформление" => "Appearance",
        "Провайдеры" => "Providers",
        "Модели" => "Models",
        "Диктовка" => "Dictation",
        "Тема" => "Theme",
        "Системная" => "System",
        "Светлая" => "Light",
        "Тёмная" => "Dark",
        "Язык интерфейса" => "Interface language",
        "Русский" => "Russian",
        "Размер интерфейса" => "Interface size",
        "Размер шрифта" => "Font size",
        "Масштаб применяется, когда вы отпускаете ползунок." => "The scale applies when you release the slider.",
        "Любой OpenAI-совместимый API: базовый URL, ключ и, при необходимости, прокси — у каждого провайдера свой." =>
            "Any OpenAI-compatible API: base URL, key and, if needed, a proxy — each provider has its own.",
        "Добавить провайдера" => "Add provider",
        "Название" => "Name",
        "Base URL (OpenAI-совместимый)" => "Base URL (OpenAI-compatible)",
        "API-ключ" => "API key",
        "Прокси для этого провайдера" => "Proxy for this provider",
        "socks5://127.0.0.1:1080 (необязательно)" => "socks5://127.0.0.1:1080 (optional)",
        "Провайдер {}" => "Provider {}",
        "Не выбрана" => "Not selected",
        "Как основная" => "Same as main",
        "Основная модель" => "Main model",
        "Для проверки знаний, плана и обучения" => "For the knowledge check, plan, and tutoring",
        "Для экзамена" => "For the exam",
        "id модели и Enter, например gpt-4o-mini" => "model id and Enter, e.g. gpt-4o-mini",
        "Основная модель используется везде; для репетитора и экзамена можно назначить свои." =>
            "The main model is used everywhere; you can assign separate models for the tutor and the exam.",
        "Проверяю…" => "Testing…",
        "Проверить соединение" => "Test connection",
        "Выберите основную модель." => "Choose the main model.",
        "Соединение работает. Ответ модели: {}" => "Connection works. Model reply: {}",
        "Параметры проверок: сколько вопросов задаёт экзамен и из скольких уровней состоят лестницы проверки знаний." =>
            "Check parameters: how many questions the exam asks and how many levels the knowledge-check ladders have.",
        "Вопросов на экзамене: от" => "Exam questions: from",
        "до" => "to",
        "Уровней в лестнице: от" => "Ladder levels: from",
        "Модель сама выбирает число вопросов экзамена в этом диапазоне." =>
            "The model picks the exam question count within this range.",
        "Распознавание выполняется на устройстве (tinyasr)." => "Recognition runs on-device (tinyasr).",
        "Удерживать кнопку" => "Hold the button",
        "Нажать — начать, ещё раз — остановить" => "Click to start, click again to stop",
        "Останавливать после паузы" => "Stop after a pause",
        "Язык диктовки (пакет en-ru-uk)" => "Dictation language (en-ru-uk package)",
        "Язык диктовки" => "Dictation language",

        // Dictation status / misc
        "Модель распознавания (~40 МБ) загрузится при первом нажатии на микрофон" =>
            "The speech model (~40 MB) downloads on the first microphone press",
        "Скачиваю модель распознавания: {} / {} КБ" => "Downloading the speech model: {} / {} KB",
        "Скачиваю модель распознавания: {} КБ" => "Downloading the speech model: {} KB",
        "Загружаю модель распознавания…" => "Loading the speech model…",
        "Готово: распознавание на устройстве (tinyasr)" => "Ready: on-device recognition (tinyasr)",
        "Не удалось открыть сессию: {}" => "Failed to open the session: {}",
        _ => return None,
    })
}
