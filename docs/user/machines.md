# Machines

Add a server you own, such as a home server that sleeps until you need it, and DevBench can wake it, show what it uses, shut it down or restart it, start or stop the virtual machines (VMs) it runs, and show its desktop or a VM's screen that you can drive with your mouse and keyboard. If you allow it, agents can do the same: run commands on the server and inside its VMs, take screenshots, and click and type, for example to test in a Windows VM. You can also have a thread do all its work there (see [Have an agent work on a machine](#have-an-agent-work-on-a-machine)).

DevBench reaches every machine over SSH from the environment you add it to. Nothing runs on the server except the commands DevBench sends over SSH.

## Add a machine

Open **Settings → Machines** and choose **Add machine**.

- **SSH target**: an alias from your SSH config or `user@host`, for example `admin@192.0.2.10`. Under **SSH options** you can set a port, an identity file and a jump host.
- **Wake-on-LAN**: the MAC address of the server's network card, for example `00:00:5E:00:53:01`. The broadcast address defaults to `255.255.255.255` and the port to 9; set the broadcast address of the server's network (such as `192.0.2.255`) if your router does not pass the default.
- **Desktop**: usually nothing to enter. DevBench finds a VNC server running on the server by itself (see [The server's desktop](#the-servers-desktop)).
- **libvirt URI**: defaults to `qemu:///system`.
- **Virtual machines**: one entry per VM, with a name and its libvirt domain name (what `virsh list --all` shows). Choose **Windows guest** or **Linux guest** to let commands run inside it. Leave the guest's address empty to have DevBench ask libvirt for it each time, which also works when it changes. After **Test connection**, the VMs DevBench found on the server are offered here to add. Leave **Screen access** on **Find automatically** unless the screen needs a password (see [A VM's screen](#a-vms-screen)).

Choose **Test connection** to check the SSH login, the server's status and libvirt before you save.

## Prepare the server

DevBench logs in without a password prompt, so the server needs:

1. **SSH key access.** Copy your public key to the server (`ssh-copy-id user@host`) and connect once from a terminal on the machine running the environment to accept the host key. DevBench never accepts host keys for you.
2. **libvirt without sudo.** Add your user to the `libvirt` group (`sudo usermod -aG libvirt $USER`, then log in again) and check that `virsh -c qemu:///system list --all` works over SSH.
3. **Power without a password**, if you want to shut it down or restart it: a line such as `admin ALL=(root) NOPASSWD: /usr/bin/systemctl poweroff, /usr/bin/systemctl reboot` in a file under `/etc/sudoers.d` (edit it with `visudo`).
4. **Wake-on-LAN**, if you want to wake it: turn it on in the server's firmware (BIOS/UEFI) and on its network card, for example with `sudo ethtool -s <interface> wol g` and a NetworkManager or systemd setting that keeps it after a reboot. The magic packet is sent from the machine running the environment, so that machine must be on the same network as the server.

## Windows and Linux guests

To run commands inside a VM, the guest needs its own SSH server and an address the server can reach:

- **Windows**: install and start OpenSSH Server (**Settings → System → Optional features**, then `Start-Service sshd` and `Set-Service sshd -StartupType Automatic`), and put your public key in the user's `.ssh\authorized_keys` (for administrators, `C:\ProgramData\ssh\administrators_authorized_keys`). Agents' commands run there as Windows PowerShell 5.1 scripts.
- **Linux**: install `openssh-server` and add your key as on the server.

DevBench connects to the guest through the server (the server acts as the jump host), so the guest does not need to be reachable from your computer directly. Accept the guest's host key once from a terminal, for example `ssh -J user@host tester@192.0.2.20`.

Screenshots come from the VM's VNC display when it has one, and otherwise from libvirt (`virsh screenshot`), which needs no setup inside the guest.

## A VM's screen

DevBench shows a VM's screen live and passes on your mouse and keyboard over VNC. It connects through SSH to the server and from there to the display, so the display never has to be reachable from your network. With **Screen access** on **Find automatically**, DevBench looks for both kinds of display below over SSH and uses the one it finds. Choose one yourself when it needs a password or listens on an unusual address:

- **QEMU display (libvirt)**: the VM's own screen, as QEMU shows it. It works from the firmware and the Windows login on, without anything installed in the guest. Give the domain a VNC display that listens on the server only, with a password of up to 8 characters, for example with `virsh edit win11`:

  ```xml
  <graphics type='vnc' port='-1' autoport='yes' listen='127.0.0.1' passwd='example1'>
    <listen type='address' address='127.0.0.1'/>
  </graphics>
  ```

  Shut the VM down and start it again, then check that `virsh domdisplay --type vnc win11` prints `vnc://127.0.0.1:0` or similar. DevBench asks libvirt for the port each time; set **Port** only if you want a fixed one. In virt-manager the same setting is **Display VNC** with the address **Localhost only**.

- **VNC server in the guest**: a VNC server running inside the VM. Use this when a graphics card is passed through to the VM, since QEMU then has no picture of it. DevBench connects through the guest's own SSH to port 5900 on the guest's loopback, so let the VNC server accept connections from the guest itself only (in TightVNC, **Allow loopback connections** and **Accept only loopback connections**). It shows what is signed in, so the guest must be up with its SSH server running. Enter a **VNC host** to connect from the server to that address instead; then set a password and allow only the server in the guest's firewall.

The **VNC password** is kept in DevBench's secret store, or read from a secret provider if you choose one, and never reaches the app. A saved password is dropped when you change where it is sent (the SSH target, the display's host, port or mode), so enter it again then. DevBench speaks VNC without encryption and with the classic VNC password, because the connection runs inside SSH; turn off TLS or VeNCrypt options on the VNC server.

## The server's desktop

A server without a monitor needs a virtual desktop. Install a desktop and a VNC server, for example Xfce and TigerVNC, and start it listening on the server only, for example `Xtigervnc :1 -localhost -SecurityTypes VncAuth -PasswordFile ~/.config/tigervnc/passwd`. DevBench finds it and reaches it through SSH. Under **Desktop** in the machine's settings, enter the password if it has one, or the port (display `:1` is 5901) if several are running.

## Watch and drive a screen

Open **Machines** in the sidebar, or **Settings → Machines**, and choose **Screen** next to the server or a running VM. From the sidebar it opens as a tab beside the thread you have open, or over the page when no thread is open.

**Open in its own window** moves the screen out of DevBench into a separate window, which you can put on another monitor. There, **Full screen** (or F11 in the desktop app) fills the monitor.

Anyone with the app open can watch. Choose **Take control** to use your mouse, wheel and keyboard there, and **Release control** to hand it back. While you hold control, agents cannot click or type there; they are told to wait. Control ends on its own a few seconds after you close the tab. The browser keeps some shortcuts for itself, so use **Ctrl+Alt+Del** in the toolbar for that combination.

## Status and quick actions

Once a machine is set up, the sidebar footer shows a **Machines** button. It and **Settings → Machines** show each machine as **Online**, **Asleep** (does not answer and can be woken), **Offline** or **Connection failed**, with its CPU, memory, GPU and disk use, and the same for each VM. The button has a green dot while a machine is on. The figures refresh every few seconds while they are on screen; otherwise DevBench checks about every 30 seconds whether a machine is on, every 10 seconds while it is off. While a machine or VM starts, shuts down or restarts, also when an agent does it, the sidebar says so above the button until it is done.

- **Wake**, **Shut down** and, in the **⋮** menu, **Restart** power the machine. Shutting down and restarting first shut its running VMs down. When one does not go down within two minutes, the machine stays on.
- **Start** and **Shut down** power a VM. Its **⋮** menu has **Restart** and **Force off**, which cuts the power.

The GPU figures come from `nvidia-smi` or the AMD driver. A card passed through to a VM belongs to that VM, so it shows there, read through the guest's SSH. Without guest access a VM shows only what libvirt knows.

## Local models and a shared GPU

A server with one GPU can run a local AI model on it or give the card to a VM, but not both at once. DevBench starts and stops both for you and keeps them apart: it does not start a model while a VM holds the GPU, and starting such a VM stops the running model first.

### Set up the server

1. **Host driver by default.** Install the GPU's driver on the server (for NVIDIA, the `nvidia` driver) and let it bind the card at boot. Do not reserve the card for VFIO at boot: no `vfio-pci.ids=` on the kernel command line and no `options vfio-pci ids=` in `/etc/modprobe.d`. `lspci -nnk` should show `Kernel driver in use: nvidia` for the card while no VM runs.
2. **Managed passthrough.** Give the VM the card as a PCI host device with `managed='yes'`, so libvirt detaches it from the host driver when the VM starts and gives it back when the VM stops. In `virsh edit win11`:

   ```xml
   <hostdev mode='subsystem' type='pci' managed='yes'>
     <source>
       <address domain='0x0000' bus='0x01' slot='0x00' function='0x0'/>
     </source>
   </hostdev>
   ```

   Pass the card's audio function (`function='0x1'`) the same way. Nothing in DevBench names the VM as a GPU VM: it reads each domain's XML and compares its host devices with the server's display devices from `lspci`.

3. **A model server with an OpenAI-compatible API**, such as `llama-server` from llama.cpp, Strata or any other, with two commands that start and stop it. The start command may wait until the model answers; that can take many minutes the first time, while it downloads. Exit code 0 means it worked. When it fails, DevBench shows the end of what it printed on stderr, or the `message` field when it prints JSON. The stop command must return only once the model has let go of the GPU, since libvirt cannot detach a card that is in use. A systemd user service per model works well, for example `systemctl --user start my-model` and `systemctl --user stop my-model`.
4. **Optional safety net.** A libvirt QEMU hook (`/etc/libvirt/hooks/qemu`) can stop the model server when a VM with the card starts, for VMs started outside DevBench. DevBench does not rely on it.

### Add the models

In the machine's settings, under **Local models**, choose **Add model** and enter:

- **Name**, such as `Coding model`.
- **Start command** and **Stop command**, run by the SSH user's login shell on the server, for example `ai start example-model --json` and `ai stop --json` for a helper script of your own.
- **Port**: where its API listens on the server, 8080 by default.
- **Health path**: what DevBench asks on that port to tell whether the model runs, `/v1/models` by default. DevBench asks with `curl` (or `wget`) on the server itself, so the API can listen on the server's loopback only.

Give each model its own port. Models on the same port are told apart only by which one DevBench started last, and after DevBench restarts the first of them in the list shows as running.

### Use them

**Machines** in the sidebar and **Settings → Machines** list the models under each machine with **Ready**, **Starting**, **Stopping** or **Stopped**, the endpoint while one is ready (`http://127.0.0.1:8080/v1` on the server), and who has the GPU: the host and its driver, a VM, or nobody while the card is bound to `vfio-pci` without a running VM.

- **Start** stops another running model first. While a VM holds the GPU, **Start** is off and the section says which VM to shut down.
- **Stop** runs the stop command.
- **Start** on a VM that needs the GPU says which model it stops, and stops it before the VM starts.

Agents with **See it** list the models with `local_model_list`, and with **Power it on and off** start and stop them with `local_model_action`. The same rules apply: an agent cannot start a model while a VM holds the GPU, and its `vm_action` start of such a VM stops the model.

## Have an agent work on a machine

Next to the branch below the message box, **Work on** chooses where a thread's agent does its work: **This computer**, a machine or one of its VMs. Each message then tells the agent to treat that machine as its computer: to clone or pull the repository there, and to read and edit files, build, run and test there with the machine tools. The agent itself still runs in this environment. You can change it at any time, also from the thread's details panel, and it applies from your next message. Agents it delegates to work in the same place.

In the thread, every command, file and screenshot from a machine carries that machine's name and icon (a Windows or Linux logo for a VM with guest access), so it stands apart from work on this computer.

It is an instruction to the agent, not a lock: use a permission mode that asks before commands if it must not touch this computer. The machine needs **Run commands** under **Agent access**, and a VM also needs guest access. Git and other tools the work needs have to be installed and signed in there. If one is missing, the agent is told to ask you before it installs it.

## Agent access

Every machine has four switches under **Agent access**, all off by default:

| Switch                     | Lets agents                                                                                                              |
| -------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| **See it**                 | List it, read its status, its VMs' states and its local models, and take screenshots of it and its VMs.                  |
| **Run commands**           | Run commands and read and write files on the server and inside its VMs, as the SSH user you configured.                  |
| **Power it on and off**    | Wake it, start its VMs and start or stop its local models. You approve every shutdown, restart and force off in the app. |
| **Use mouse and keyboard** | Click, drag, scroll, type and press keys on its desktop and the screens of its VMs that have a VNC display.              |

Agents get the machine tools (`machine_list`, `machine_status`, `machine_wake`, `machine_power`, `machine_exec`, `machine_read_file`, `machine_write_file`, `vm_list`, `vm_action`, `local_model_list`, `local_model_action`, `vm_screenshot`, `vm_act`) in their next session once any machine allows anything. Each call is checked against that machine's switches when it runs, and appears in the thread's activity like any other tool call.

**Run commands** gives an agent a shell on the server with the SSH user's rights. Use a user without sudo, or one limited to what you want agents to do.

`vm_act` takes a list of actions and returns a screenshot afterwards when **See it** is also on. Its coordinates are pixels of the last screenshot the agent took of that VM, which DevBench scales back to the screen, so agents take a screenshot first. Open the VM's screen in the app to watch what an agent does, and take control to stop it.

**Use mouse and keyboard** lets an agent do whatever the logged-in user of that VM can do, and anything on the screen, including passwords and messages, ends up in the agent's conversation and with its provider. Give agents a VM, or a user account in it, that holds nothing you would not show them. Frames are not stored by DevBench.
