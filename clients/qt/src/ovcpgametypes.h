#pragma once
// The game types, in Sessions (#49, #65, #88, #351): the pads of a game and the songs loaded on them, as a file on this computer (a
// preset, such as "F14 - Brinken"). Load one: the server says what it would do (GAMETYPE CHECK), the operator
// confirms, then GAMETYPE LOAD. Change the pads (LANE ADD, SET, REMOVE), and save them (GAMETYPE GET).
//
// A preset is a game type as the server reads it, plus "client": what is this app's alone, taken off before the
// server gets it. {"pads": [{"lane": "1-60"}, {"lane": "1-25", "show": false}]} is the pads' order on the screen and
// those without a shortcut; "shortcuts" are In-game's, once they were edited (shortcuts.h), and "deck" what the
// first Stream Deck's keys do ({"size": "8x4", "keys": {…}}, as Control keeps it) and "decks" the others', by serial number. Keys of it that this version does not know are kept.
//
// The presets are those that come with the program, which nobody can change, and the .json files of a folder (Documents/OV DJ).

#include "shortcuts.h"

#include <QJsonObject>
#include <QObject>
#include <QSize>
#include <QSettings>
#include <QTimer>
#include <QVariantList>
#include <QVariantMap>
#include <functional>

class OvcpClient;
class OvcpGame;
class Control;
struct OvcpMessage;

class OvcpGameTypes : public QObject {
    Q_OBJECT
    /// Those that come with the program (`comes`), then the folder's, by name: {file (its path), name, description, comes, current,
    /// lanes, shortcuts, songs, automations}.
    Q_PROPERTY(QVariantList presets READ presets NOTIFY presetsChanged)
    Q_PROPERTY(QString folder READ folder CONSTANT)
    /// The preset loaded or saved last: its name and file name, empty for none.
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(QString file READ file NOTIFY changed)
    /// The pads, their songs or their look are not as in that file.
    Q_PROPERTY(bool dirty READ dirty NOTIFY changed)
    /// "7 shortcuts, 2 sound effects", or "No shortcuts yet: load a game type."
    Q_PROPERTY(QString nowText READ nowText NOTIFY changed)
    /// The preview card, empty when none: {kind: "preview"|"done"|"error", title, name, description, after, gone,
    /// missing, mustStop, unsaved (the preset whose changes would be lost)}.
    Q_PROPERTY(QVariantMap preview READ preview NOTIFY previewChanged)
    Q_PROPERTY(bool busy READ busy NOTIFY previewChanged)
    /// In-game's shortcuts are being edited (#351): `blocks` are then the draft, which nothing else uses until it is done.
    /// {id, name, own (its own name), icon, color, size, x, y, w, h, sizes: {S, M, L: there is room}, lane, actions: [{kind, arg}]}.
    Q_PROPERTY(bool editing READ editing NOTIFY draftChanged)
    Q_PROPERTY(QVariantList blocks READ blocks NOTIFY draftChanged)
    Q_PROPERTY(int blockRows READ blockRows NOTIFY draftChanged)
    /// There is a cell for one more.
    Q_PROPERTY(bool blockRoom READ blockRoom NOTIFY draftChanged)

public:
    /// `dir`: where the shipped game types are (index.json and the files), a qrc path in the app.
    OvcpGameTypes(OvcpClient *client, OvcpGame *game, const QString &dir = ":/gametypes", QObject *parent = nullptr);

    QVariantList presets() const { return m_presets; }
    /// OVDJ_PRESETS (the tests), else Documents/OV DJ.
    QString folder() const { return m_folder; }
    void setFolder(const QString &path) { m_folder = path; }
    QString name() const { return m_name; }
    QString file() const;
    bool dirty() const { return m_dirty; }
    QString nowText() const;
    QVariantMap preview() const { return m_preview; }
    bool busy() const { return m_busy; }
    bool editing() const { return !m_draft.isEmpty(); }
    QVariantList blocks() const;
    int blockRows() const { return Shortcuts::rows(m_draft); }
    bool blockRoom() const;
    /// The Stream Decks' keys are part of a preset: the first deck's as "deck", and those of the others by their serial numbers,
    /// as "decks".
    /// What a game type keeps of a Stream Deck: its keys. Control is one.
    class DeckKeys {
    public:
        virtual ~DeckKeys() = default;
        virtual QString serial() const = 0;
        virtual QSize size() const = 0;
        virtual void setSize(const QSize &size) = 0;
        virtual QJsonObject keys() const = 0;
        virtual void setKeys(const QJsonObject &keys) = 0;
        /// The standard layout again.
        virtual void clearKeys() = 0;
        /// Its keys are still as they were kept before there was one grid (#88).
        virtual bool fromBefore() const = 0;
    };
    /// Where the decks are, in their order; decksChanged() when one came or went or has other keys, deckAdded() for a new one.
    void setDecks(std::function<QList<DeckKeys *>()> decks) { m_decks = std::move(decks); }
    void decksChanged() { check(); }
    void deckAdded(DeckKeys *deck);

    // ---- the files ----
    /// Reads the folder again; made when it is not there yet.
    Q_INVOKABLE void readPresets();
    /// Previews a preset (a path or a file:// URL).
    Q_INVOKABLE void loadFile(const QString &pathOrUrl);
    /// Loads the preset previewed; music that plays is cut first.
    Q_INVOKABLE void confirm();
    Q_INVOKABLE void cancel();
    /// The standard game type in one click: at once on a server with no pads, else through the preview.
    Q_INVOKABLE void loadStandard();
    /// Saves the pads to the preset's own file.
    Q_INVOKABLE void save();
    /// Saves them as a preset named `name` in the folder. False, and nothing saved, when another preset has that file
    /// name and `replace` is not set.
    Q_INVOKABLE bool saveAs(const QString &name, bool replace);
    /// A plan taken to another computer on a stick (#179): a copy there, in place of an older one of that name; and one read
    /// from there, which is no file of this computer until it is saved.
    Q_INVOKABLE void saveCopy(const QString &name, const QString &folder);
    /// A preset's file as it is, to a stick.
    Q_INVOKABLE void copyFile(const QString &path, const QString &folder);
    /// Another name, for the file too. False, and nothing done, when that is taken.
    Q_INVOKABLE bool renameFile(const QString &path, const QString &name);
    Q_INVOKABLE void deleteFile(const QString &path);
    /// One of this name comes with the program, and is never overwritten.
    Q_INVOKABLE bool comes(const QString &name) const;
    Q_INVOKABLE void loadCopy(const QString &path);

    // ---- the pads ----
    Q_INVOKABLE void setShow(const QString &addr, bool on);
    /// Moves a pad `by` places on the screen, within its group.
    Q_INVOKABLE void movePad(const QString &addr, int by);
    /// To the place `at` among the other lanes of a group (#264): its own, or another, where the server moves it to.
    Q_INVOKABLE void placeLane(const QString &addr, int ch, int at);
    /// A new lane in a group, in any but the first a sound effect (it loops); `added` tells its address.
    /// `look`: {name, color, icon, resume, mix, cut, then: {to, n, beat}, with: [addr]}, what is not standard sent with it (#313).
    Q_INVOKABLE void addLane(int ch, const QVariantMap &look);
    /// What of a lane's setup is other than it `was`, in one command.
    Q_INVOKABLE void setLane(const QString &addr, const QVariantMap &was, const QVariantMap &look);
    Q_INVOKABLE void removePad(const QString &addr);
    /// The buses shown (#314), kept with the game type: one more of those in the server's default.toml, or one less. One with
    /// lanes stays, and so does the last: refused, with the reason.
    Q_INVOKABLE void addBus(int ch);
    Q_INVOKABLE void removeBus(int ch);
    /// The sport of what is there now (#441), "" for none: the picture behind In-game, on every screen; it is saved with the game type.
    Q_INVOKABLE void setSport(const QString &sport);
    Q_INVOKABLE void rename(const QString &addr, const QString &name);
    /// A flag of the pad: "AUTO" (the next song starts by itself), "LOOP" (over again after the last song),
    /// "SHUFFLE" (in a random order, a new one each round), "HOLD" (a stop pauses it) or "RESUME" (it comes back after another pad).
    Q_INVOKABLE void setFlag(const QString &addr, const QString &flag, bool on);
    /// The lane it goes over to (#220), in `n` beats, or a crossfade of `n` ms; none with an empty `to`.
    Q_INVOKABLE void setThen(const QString &addr, const QString &to, int n, bool beat);
    /// A lane that starts with a press of this one, or no longer does.
    Q_INVOKABLE void setWith(const QString &addr, const QString &other, bool on);

    // ---- In-game's shortcuts (#351) ----
    Q_INVOKABLE void edit();
    /// Ends it: keeps what was changed, until the game type is saved, or forgets it.
    Q_INVOKABLE void editDone(bool keepIt);
    /// As the game type came: a shortcut for each lane, and the four buttons.
    Q_INVOKABLE void asItCame();
    Q_INVOKABLE void moveBlock(const QString &id, int x, int y);
    /// Where it would be if it were let go there.
    Q_INVOKABLE QRect blockMovedTo(const QString &id, int x, int y) const;
    Q_INVOKABLE void sizeBlock(const QString &id, const QString &size);
    /// `is`: {name, icon, color, size, actions}, as in `blocks`; an empty `id`: a new one. Empty: done, else why not.
    Q_INVOKABLE QString setBlock(const QString &id, const QVariantMap &is);
    Q_INVOKABLE void copyBlock(const QString &id);
    /// The last one that cuts all sound stays: false.
    Q_INVOKABLE bool mayRemoveBlock(const QString &id) const { return Shortcuts::mayRemove(m_draft, id); }
    Q_INVOKABLE void removeBlock(const QString &id);

signals:
    void changed();
    void draftChanged();
    void presetsChanged();
    void previewChanged();
    void toast(const QString &text);
    /// Saved to this path.
    void savedTo(const QString &path);
    void added(const QString &addr);
    void moved(const QString &addr, const QString &to); // it has another address now
    /// placeLane() is done: from the place `wasAt` of its bus to the place `at`, now with the address `as`.
    void placed(const QString &addr, int wasAt, const QString &as, int at);

private:
    void previewText(const QString &text, const QString &path);
    void load(const QString &json, const QString &name);
    QJsonArray shipped() const;
    /// One that comes with the program, `entry` in the list of them, with its names in the language used now when the list has them.
    QJsonObject shippedFile(const QJsonObject &entry) const;
    /// A file's text; of one that comes with the program, as shippedFile().
    QString textOf(const QString &path) const;
    bool isShipped(const QString &path) const { return path.startsWith(m_dir + "/"); }
    void write(const QString &name, const QString &path, bool copy = false);
    QVariantMap planFound(const QJsonObject &said) const;
    void fail(const QString &why);
    /// Sends a pad's change; a refusal is told.
    void send(const QString &cmd, const QString &what, std::function<void()> done = {});
    /// Takes `client` as this app's part: the pads' order and those hidden.
    void setBuses(QList<int> shown);
    void applyClient(const QJsonObject &client);
    /// This app's part of a game type read, with an order for In-game (#353): its own, else the one it was shipped with, else
    /// the order of the lanes in the file, which a person wrote. The lanes' own order says what covers what.
    QJsonObject laidOut(const QJsonObject &gt, QJsonObject own) const;
    /// The keys a preset has for `deck`, the n-th in the list; empty when it has none.
    static QJsonObject deckOf(const QJsonObject &own, const DeckKeys *deck, int n);
    /// The decks' keys of a preset just loaded; one that has none for a deck leaves it as it is.
    void applyDecks(const QJsonObject &own);
    static void applyDeck(DeckKeys *deck, const QJsonObject &d);
    /// Loading the preset would change a deck's keys.
    bool decksDiffer(const QJsonObject &own) const;
    /// `own` with the decks' keys as they are now. What it has of decks that are not here stays.
    QJsonObject withDecks(QJsonObject own) const;
    /// The shortcuts as they are kept, for the lanes there are now.
    Shortcuts::List kept() const;
    QStringList known() const; // the lanes there were when they were kept
    void keepShortcuts(const Shortcuts::List &list);
    QStringList playing() const;
    QStringList laneUse() const; // every lane, in the order for use
    QStringList laneOrder(int ch = 0) const; // of one group, or all
    void placeAgain();
    QJsonObject clientPart() const;
    /// What a file would hold now, as a hash: the same however far the songs have played.
    QString mark() const;
    void check();
    /// The pads as they are are the file's: taken once the server's events have settled.
    void settle();
    void keep();

    OvcpClient *m_client;
    OvcpGame *m_game;
    QString m_dir, m_folder;
    QVariantList m_presets;
    QSettings m_store;
    QString m_path, m_name, m_description;
    QJsonObject m_own; // "client" of the file, as loaded
    QString m_saved;   // mark() of the file
    Shortcuts::List m_draft; // while they are edited
    QStringList m_played;    // the lanes that played as that began
    std::function<QList<DeckKeys *>()> m_decks = [] { return QList<DeckKeys *>(); };
    bool m_dirty = false;
    QTimer m_settle;
    QVariantMap m_preview;
    // the preset previewed: for the server as one line, its path and this app's part
    QString m_json, m_newPath, m_newDescription;
    QJsonObject m_newOwn;
    bool m_busy = false;
    int m_stops = 0;       // how often it may still be tried again while the music that was cut ends
    bool m_look = true;   // at the next state: a server with nothing on it gets the standard one
    bool m_quiet = false; // which nobody asked for, and nothing is said of it
};
