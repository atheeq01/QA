import sys
import tkinter as tk


def main():
    token, total = sys.argv[1:]
    window = tk.Tk()
    window.title(f"QA Forge Tk {token}: ready")
    button = tk.Button(window, text="Check quote")

    def quote():
        window.title(f"QA Forge Tk {token}: {total}")

    button.configure(command=quote)
    button.pack(padx=48, pady=32)
    window.bind("<space>", lambda _event: quote())
    window.after(12000, window.destroy)
    window.mainloop()


if __name__ == "__main__":
    main()
