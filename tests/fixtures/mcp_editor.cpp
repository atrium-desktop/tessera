// A real Qt editor. Qt owns focus, text editing, button handling and the save.
#include <QApplication>
#include <QPushButton>
#include <QSaveFile>
#include <QTextEdit>
#include <QVBoxLayout>

int main(int argc, char **argv) {
    QApplication app(argc, argv);
    if (argc != 2) return 2;
    const QString destination = QString::fromLocal8Bit(argv[1]);
    QWidget window;
    window.setWindowTitle("Tessera qualification editor");
    window.resize(640, 400);
    QVBoxLayout layout(&window);
    QTextEdit editor;
    editor.setAcceptRichText(false);
    editor.setTabChangesFocus(true);
    QPushButton save("Save document");
    save.setStyleSheet("border: 2px solid black; background: #00cc20; color: black; padding: 16px");
    layout.addWidget(&editor);
    layout.addWidget(&save);
    QObject::connect(&save, &QPushButton::clicked, [&] {
        QSaveFile file(destination);
        const auto bytes = editor.toPlainText().toUtf8();
        if (file.open(QIODevice::WriteOnly) && file.write(bytes) == bytes.size() && file.commit())
            window.setWindowTitle("Document saved");
        else
            window.setWindowTitle("Save failed");
    });
    window.show();
    editor.setFocus();
    return app.exec();
}
