<p align="center">
  <img src="assets/icon/icon.png" width="96" height="96" alt="">
</p>
<h1 align="center">BitSpring Video</h1>
<p align="center">
  <strong>Видеоплеер, который подстраивает HDR под ваш экран.</strong><br>
  Откройте фильм на Mac и посмотрите, как плеер передаёт самые яркие детали.
</p>
<p align="center">
  <a href="https://video.bitspring.app/ru/">Сайт</a> ·
  <a href="https://play.google.com/store/apps/details?id=app.bitspring.video">Android TV в Google Play</a> ·
  <a href="#быстрый-старт">Быстрый старт</a> ·
  <a href="https://video.bitspring.app/ru/support/">Поддержка</a> ·
  <a href="REFERENCE.md">Справочник на английском</a> ·
  <a href="README.md" lang="en">English</a>
</p>

![Восход над Землёй в BitSpring Video. Панель сигнала показывает, что заявленная пиковая яркость ролика HDR10 в 1000 нит укладывается в диапазон дисплея до 1317 нит.](assets/readme/Poster-ru.jpg)

<p align="center">
  <a href="assets/readme/Orbit.mp4"><strong>Открыть Orbit в HDR10</strong></a> · 4K HEVC · 24 кадра/с · 8 секунд · 1,1 МиБ<br>
  <sub>Здесь снимок показан в SDR. Для проверки HDR на своём экране откройте исходный ролик в BitSpring Video.</sub>
</p>

## Быстрый старт

**Android TV 9 или новее:** установите плеер из [Google Play](https://play.google.com/store/apps/details?id=app.bitspring.video).

**Mac:** плеер собирается из исходного кода. Нужен **Mac с процессором Apple и macOS 26 или новее**. Установите Xcode Command Line Tools, Homebrew и актуальную стабильную версию Rust. Выполните из корня репозитория следующие команды.

```sh
brew install ffmpeg dav1d libplacebo libass molten-vk vulkan-loader pkgconf ncnn
cargo build --locked --release -p bitspring-video
./target/release/bitspring-video assets/readme/Orbit.mp4
```

Чтобы запускать плеер из Finder, выполните `scripts/bundle-macos.sh` и откройте `target/bundle/BitSpring Video.app`. Перетащите фильм в окно или нажмите <kbd>⌘</kbd> + <kbd>O</kbd>. Сборка с библиотеками Homebrew предназначена для личного использования. Подробности о зависимостях и распространении есть в [инструкции для Mac](REFERENCE.md#building-mac).

## Доходит ли HDR до экрана?

Нажмите <kbd>I</kbd> во время просмотра. **Панель сигнала** сравнивает диапазон яркости видео с возможностями дисплея и показывает параметры вывода. **Золотистый** цвет означает, что изображение укладывается в диапазон экрана или передаётся в исходном диапазоне. **Фиолетовый** означает, что плеер адаптирует картинку.

В метаданных *Orbit* указана пиковая яркость **1000 нит**. Дисплей на снимке сообщает о пределе в **1317 нит**, так что яркие детали восхода укладываются в его диапазон. На менее ярком дисплее плеер в автоматическом режиме сожмёт диапазон. Если HDR выключен, ролик воспроизведётся в SDR. Для внешнего экрана на Mac проверьте переключатель HDR в разделе **Системные настройки → Дисплеи**.

| Режим вывода | Как работает |
| --- | --- |
| **Авто** | Плеер адаптирует HDR10 и HLG к активному экрану. Видео в SDR остаётся в SDR. |
| **Как в файле** | Плеер запрашивает исходный диапазон и передаточную функцию видео. |
| **SDR** | Плеер переводит HDR в SDR даже на экране с поддержкой HDR. |

Фактическая яркость зависит от системы и дисплея. На Mac плеер может учитывать [метаданные Dolby Vision](REFERENCE.md#dolby-vision-on-mac) при выводе HDR10. Сам телевизор при этом в режим Dolby Vision не переключается.

## Во время просмотра

<p align="center">
  <a href="assets/readme/subtitles-ru.jpg"><img src="assets/readme/subtitles-ru.jpg" width="49%" alt="Северное сияние и субтитры на двух языках над кадром и под ним"></a>
  <a href="assets/readme/picture-ru.jpg"><img src="assets/readme/picture-ru.jpg" width="49%" alt="Настройки изображения поверх ролика Spiral"></a>
</p>

- **Субтитры на двух языках.** Выведите оригинал и перевод над кадром и под ним. Для HDR можно отдельно задать яркость текста.
- **Изображение.** Сравнивайте настройки на паузе, повышайте разрешение видео и подстраивайте частоту обновления экрана под фильм в полноэкранном режиме.
- **Звук.** «Чёткая речь» подчёркивает диалоги при сведении многоканального звука. «Ночной звук» смягчает громкие сцены.
- **Сериалы.** Продолжайте просмотр с выбранными дорожками, ищите нужный момент по миниатюрам и пропускайте заставки. Плеер находит их по главам или повторяющемуся звуку.

Для просмотра MKV, MP4, MOV и WebM учётная запись не нужна. На совместимых Mac VideoToolbox декодирует HEVC, H.264, AV1 и VP9 аппаратно. За программное декодирование отвечает FFmpeg.

[Клавиши и команды](REFERENCE.md#running) · [Просмотр на телевизоре](REFERENCE.md#films-from-the-computer-on-the-television) · [Конфиденциальность](https://video.bitspring.app/ru/privacy/)

## Платформы

| Сборка | Что проверено |
| --- | --- |
| [macOS](REFERENCE.md#building-mac) | Основная платформа. Интерфейс SwiftUI на 24 языках, 10-битный вывод HDR и преобразование HDR в SDR. |
| [Windows](REFERENCE.md#building-windows) | WinUI 3 и Direct3D 11. HDR, аппаратное декодирование и RTX Video опробованы на одной машине (RTX 5080, экран HDR10). Звук ещё предстоит проверить на реальном оборудовании. |
| [Android TV](REFERENCE.md#building-android-tv) | Опубликована в [Google Play](https://play.google.com/store/apps/details?id=app.bitspring.video), на русском и английском. Dolby Vision профиля 8.1 проверен на Shield TV Pro. Выводом видео и преобразованием яркости управляет устройство. |

## Как помочь проекту

Начните с [обзора исходного кода](REFERENCE.md#layout). В общем ядре на Rust выделены модули [выбора сигнала](crates/display), [декодирования и вывода видео](crates/engine), [звука и синхронизации](crates/audio) и [управления воспроизведением](crates/player). Тесты модуля дисплеев запускаются командой `cargo test --locked -p bsv-display`.

Если возникла проблема, [создайте задачу](https://github.com/crash2bash/bitspring-video/issues). Укажите версию системы, модель дисплея, состояние HDR и шаги для воспроизведения ошибки. На Mac эти команды покажут характеристики дисплея и параметры вывода для выбранного файла.

```sh
./target/release/bitspring-video --displays
./target/release/bitspring-video --info assets/readme/Orbit.mp4
```

Перед публикацией удалите из журнала личные пути и идентификаторы. Если вы меняете обработку изображения, укажите формат исходника и параметры вывода до и после изменения.

BitSpring Video распространяется по [GNU General Public License версии 3 (только этой версии)](LICENSE). Версиями, которые уже вышли под MIT, можно пользоваться на прежних условиях; в [NOTICE](NOTICE) сохранены исходные уведомления об авторских правах и лицензии. У сторонних библиотек свои лицензии: [Использованные библиотеки](https://video.bitspring.app/ru/credits/)
