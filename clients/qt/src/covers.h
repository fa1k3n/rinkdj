#pragma once
// The songs' real covers for the pages (#82): which are here, and asking for those that are not. A file's comes from the server
// (`THUMBNAIL`), any other from its own address (ArtCache).

#include <QObject>
#include <QSet>

class OvcpClient;

class Covers : public QObject {
    Q_OBJECT
    /// Goes up each time one has come, for bindings that use ready().
    Q_PROPERTY(int rev READ rev NOTIFY changed)
public:
    explicit Covers(OvcpClient *client, QObject *parent = nullptr);
    /// Whether the cover at this address (OvcpClient::trackArt) is here; the first call asks for it.
    Q_INVOKABLE bool ready(const QString &url);
    int rev() const;

signals:
    void changed();

private:
    OvcpClient *m_client;
    QSet<QString> m_asked; // the files' that have been asked for
};
