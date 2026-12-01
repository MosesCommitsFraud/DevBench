// @effect-diagnostics cryptoRandomUUID:off -- An injected classic script without an Effect runtime.
/**
 * The page's `Notification` as Windows toasts. A click on a toast comes back as the
 * notification's `click` event, which focuses the window and opens what it is about, as
 * Chromium's notifications do in the Electron shell.
 */

export interface NotificationHost {
  readonly show: (input: {
    readonly id: string;
    readonly title: string;
    readonly body: string;
    readonly silent: boolean;
    readonly requireInteraction: boolean;
  }) => Promise<void>;
  readonly close: (id: string) => Promise<void>;
  /** Reports the id of a clicked notification. */
  readonly onClick: (listener: (id: string) => void) => void;
}

export function installNotifications(host: NotificationHost): void {
  // Ids are random so a toast from before a reload never clicks a notification made after it.
  const shown = new Map<string, DesktopNotification>();
  const tagged = new Map<string, DesktopNotification>();

  class DesktopNotification extends EventTarget {
    static {
      host.onClick((id) => {
        const notification = shown.get(id);
        if (notification !== undefined) notification.#fire("click");
      });
    }
    static readonly permission: NotificationPermission = "granted";
    static requestPermission(): Promise<NotificationPermission> {
      return Promise.resolve("granted");
    }
    readonly title: string;
    readonly body: string;
    readonly tag: string;
    readonly silent: boolean;
    readonly requireInteraction: boolean;
    onclick: ((event: Event) => void) | null = null;
    onclose: ((event: Event) => void) | null = null;
    onerror: ((event: Event) => void) | null = null;
    onshow: ((event: Event) => void) | null = null;
    readonly #id = crypto.randomUUID();
    constructor(title: string, options?: NotificationOptions) {
      super();
      this.title = title;
      this.body = options?.body ?? "";
      this.tag = options?.tag ?? "";
      this.silent = options?.silent ?? false;
      this.requireInteraction = options?.requireInteraction ?? false;
      // A notification with the tag of a shown one replaces it.
      if (this.tag !== "") {
        const replaced = tagged.get(this.tag);
        if (replaced !== undefined) replaced.#remove();
        tagged.set(this.tag, this);
      }
      shown.set(this.#id, this);
      void host
        .show({
          id: this.#id,
          title,
          body: this.body,
          silent: this.silent,
          requireInteraction: this.requireInteraction,
        })
        .then(
          () => this.#fire("show"),
          () => {
            this.#forget();
            this.#fire("error");
          },
        );
    }
    close(): void {
      if (this.#remove()) this.#fire("close");
    }
    #forget(): boolean {
      if (tagged.get(this.tag) === this) tagged.delete(this.tag);
      return shown.delete(this.#id);
    }
    #remove(): boolean {
      if (!this.#forget()) return false;
      void host.close(this.#id).catch(() => undefined);
      return true;
    }
    #fire(type: "click" | "close" | "error" | "show"): void {
      const event = new Event(type);
      this[`on${type}`]?.(event);
      this.dispatchEvent(event);
    }
  }

  Object.defineProperty(window, "Notification", {
    configurable: true,
    writable: true,
    value: DesktopNotification,
  });
}
