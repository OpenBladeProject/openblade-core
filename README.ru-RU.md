<div align="center">
  <a href="https://openblade.sh/ru-RU/#features"><img src="docs/images/openblade-showcase.webp" width="100%" alt="Открыть галерею OpenBlade: «Обзор», «Телеметрия» и «Подсветка»"></a>
  <h1>Управляйте Razer Blade без Synapse</h1>
  <p>Настраивайте скорость вентиляторов, предел заряда и подсветку клавиатуры из трея Windows.<br>
  OpenBlade — бесплатное приложение с открытым исходным кодом. Регистрация не нужна.</p>
  <p><a href="https://github.com/OpenBladeProject/openblade-core/releases/latest/download/OpenBlade-Setup.exe"><img src="docs/images/download.ru-RU.svg" alt="Скачать для Windows" width="240"></a></p>
  <p><a href="#supported-laptops">Найти свою модель</a> &nbsp; · &nbsp; <a href="docs/ru-RU/README.md">Руководство</a> &nbsp; · &nbsp; <a href="CHANGELOG.md">Что нового</a></p>
  <p><a href="README.md">English</a> &nbsp; · &nbsp; <a href="README.zh-CN.md">简体中文</a> &nbsp; · &nbsp; Русский</p>
</div>

<a id="features"></a>

## Как вы используете свой Blade?

**За рабочим столом.** Если ноутбук подолгу подключён к сети, ограничьте заряд
аккумулятора. Чтобы вентиляторы работали тише, снизьте обороты или задайте, как быстро
вентиляторы будут вращаться при разных температурах.

**В игре.** Создайте [профиль](docs/application-profiles.md) для каждой игры.
При запуске игры OpenBlade может включить HDR, изменить частоту обновления
экрана и включить любимую [подсветку клавиатуры](docs/images/openblade-lighting.png).

**В дороге.** Настройте автоматический переход в режим энергосбережения при
отключении от сети. Проверяйте энергопотребление на [панели управления](docs/images/openblade-dashboard.png)
и находите приложения, которые не дают видеокарте NVIDIA перейти в спящий режим.

OpenBlade хранит отдельные настройки для адаптера полной мощности, маломощного
адаптера и аккумулятора. Профили переключаются, даже когда окно закрыто.

<details>
<summary><strong>Другие возможности</strong></summary>

- Выберите режим питания, автоматическую или фиксированную скорость вентиляторов
  и настройте смещение частот видеокарты NVIDIA. С адаптером полной мощности можно
  включить HyperBoost как с охлаждающей подставкой, так и без неё.
- Следите за состоянием аккумулятора, меняйте порядок показаний датчиков и
  [сравнивайте на графиках температуру, скорость вентиляторов и расход заряда](docs/telemetry-and-battery-history.md).
  Сохраняйте показания в CSV и просматривайте историю работы аккумулятора в Windows.
- [Не давайте приложениям использовать GPU NVIDIA при работе от аккумулятора](docs/gpu-battery-block.md), чтобы он оставался в спящем режиме, или [паркуйте GPU](docs/gpu-park.md) на RZ09-0581. Обе функции экспериментальные.
- Настройте подсветку логотипа на крышке, реакцию подсветки на нажатия клавиш
  и индикацию отключения звука. Загружайте файлы Razer `.chroma` и делитесь пресетами `.oblight`.
- Настройте яркость экрана, поведение функциональных клавиш и сочетания M1–M5 с клавишей Fn.
- Задайте скорость вентилятора [Razer Laptop Cooling Pad](docs/cooling-pad.md) или
  настройте, как она меняется при нагреве. Синхронизируйте подсветку подставки с клавиатурой.
  Поддержка подставки экспериментальная.

</details>

<a id="supported-laptops"></a>

## Поддерживаемые ноутбуки

Для OpenBlade нужна **Windows 11 x64 версии 24H2 или новее**. Поддерживаются
отдельные модели Blade 14, 15, 16, 17, 18, Pro 17 и Stealth 13. Набор функций зависит от модели.

<details>
<summary><strong>Все 39 моделей по годам выпуска</strong></summary>

| Ноутбук | Номер модели |
| --- | --- |
| Razer Blade 16 (2026) | `RZ09-0581` |
| Razer Blade 18 (2026) | `RZ09-0582` |
| Razer Blade 16 (2025) | `RZ09-0528` |
| Razer Blade 18 (2025) | `RZ09-0529` |
| Razer Blade 14 (2025) | `RZ09-0530` |
| Razer Blade 14 (2024) | `RZ09-0508` |
| Razer Blade 16 (2024) | `RZ09-0510` |
| Razer Blade 18 (2024) | `RZ09-0509` |
| Razer Blade 16 (2023) | `RZ09-0483` |
| Razer Blade 14 (2023) | `RZ09-0482` |
| Razer Blade 18 (2023) | `RZ09-0484` |
| Razer Blade 15 (2023) | `RZ09-0485` |
| Razer Blade 14 (2022) | `RZ09-0427` |
| Razer Blade 15 (2022) | `RZ09-0421` |
| Razer Blade 17 (2022) | `RZ09-0423` |
| Razer Blade 14 (2021) | `RZ09-0370` |
| Razer Blade 17 (середина 2021 года) | `RZ09-0406` |
| Razer Blade 15 Advanced (середина 2021 года) | `RZ09-0409` |
| Razer Blade 15 Base (начало 2021 года) | `RZ09-0369` |
| Razer Blade 15 Base (середина 2021 года) | `RZ09-0410` |
| Razer Blade 15 Advanced (начало 2021 года) | `RZ09-0367` |
| Razer Blade Pro 17 (начало 2021 года) | `RZ09-0368` |
| Razer Blade 15 Base (начало 2020 года) | `RZ09-0328` |
| Razer Blade 15 Advanced (начало 2020 года) | `RZ09-0330` |
| Razer Blade 15 Base (конец 2020 года) | `RZ09-0351` |
| Razer Blade Pro 17 (начало 2020 года) | `RZ09-0329` |
| Razer Blade Stealth 13 (начало 2020 года) | `RZ09-03102` |
| Razer Blade Stealth 13 (конец 2020 года) | `RZ09-0327` |
| Razer Blade 15 Advanced (середина 2019 года) | `RZ09-0301` |
| Razer Blade 15 Advanced (конец 2019 года) | `RZ09-0313` |
| Razer Blade 15 Base (2019) | `RZ09-0300` |
| Razer Blade Pro 17 (2019) | `RZ09-0287` |
| Razer Blade Pro 17 (конец 2019 года) | `RZ09-0314` |
| Razer Blade 15 Advanced (начало 2019 года) | `RZ09-0288` |
| Razer Blade 15 Studio Edition (конец 2019 года) | `RZ09-03135` |
| Razer Blade Stealth 13 (начало 2019 года) | `RZ09-0281` |
| Razer Blade Stealth 13 (конец 2019 года) | `RZ09-0310` |
| Razer Blade 15 Advanced (2018, чёрный или Mercury White) | `RZ09-0238` |
| Razer Blade 15 Base (2018) | `RZ09-0270` |

См. [функции и результаты тестирования по моделям](docs/ru-RU/experimental-blade-support.md).

</details>

**Не нашли свой Blade?** Выберите в OpenBlade пункт **Помочь добавить поддержку**,
сохраните отчёт об идентификации и приложите его к
[запросу на поддержку](https://github.com/OpenBladeProject/openblade-core/issues/new?template=device-support.yml).

<a id="install"></a>

## С чего начать

1. Скачайте **OpenBlade-Setup.exe** со страницы [последнего выпуска](https://github.com/OpenBladeProject/openblade-core/releases/latest).
2. Дважды щёлкните файл и выберите **Установить**. При необходимости установщик
   запросит права администратора. Если .NET 10 Desktop Runtime отсутствует, установщик предложит его установить.
3. Выберите **Запустить OpenBlade**. В дальнейшем открывайте приложение из трея Windows.

<a id="using-it-with-synapse"></a>

<details>
<summary><strong>Можно ли оставить Synapse для других устройств Razer?</strong></summary>

OpenBlade работает самостоятельно. Чтобы пользоваться обеими программами,
найдите свою модель в списке [Synapse Blade Blocker](https://github.com/OpenBladeProject/synapse-blade-blocker)
и установите патч по инструкции. Перед [совместным запуском](docs/ru-RU/synapse-blade-blocker.md) OpenBlade проверит патч.

</details>

<details>
<summary><strong>Нужны ли дополнительные драйверы?</strong></summary>

Для основных функций дополнительные драйверы не нужны. На Blade 16 (2025 и 2026)
при нажатии клавиш яркости появляется стандартный индикатор Windows, если установлен
[драйвер Razer для вашей модели](docs/ru-RU/razer-brightness-driver-package.md).
Без него появляется индикатор OpenBlade.

</details>

<details>
<summary><strong>Профили, языки, обновления и удаление</strong></summary>

Каждый пользователь Windows может сохранять, импортировать и экспортировать свои
профили. Интерфейс доступен на английском, упрощённом китайском и русском языках.

Проверка обновлений необязательна. На выбор есть два канала: Stable и Nightly.
Тестовые сборки Nightly могут быть не подписаны, поэтому Windows может показать предупреждение.

Чтобы удалить OpenBlade, откройте **Параметры Windows → Приложения → Установленные приложения**.
Профили можно сохранить или удалить вместе с приложением.

</details>

<a id="development"></a>

## Участие в проекте

[Руководство разработчика](docs/developer-guide.md) · [Правила участия](AGENTS.md) · [Версии](VERSIONING.md) · [Документация](https://github.com/OpenBladeProject/openblade-docs) · [Фирменные материалы](https://github.com/OpenBladeProject/openblade-branding)

<a id="license"></a>

[GNU General Public License версии 3 или новее](LICENSE)
