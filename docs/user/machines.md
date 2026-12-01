# Machines

Add a server you own, such as a home server that sleeps until you need it, and DevBench can wake it, show whether it is up, start or stop the virtual machines (VMs) it runs, and show a VM's screen that you can drive with your mouse and keyboard. If you allow it, agents can do the same: run commands on the server and inside its VMs, take screenshots, and click and type in a VM, for example to test in a Windows VM.

DevBench reaches every machine over SSH from the environment you add it to. Nothing runs on the server except the commands DevBench sends over SSH.

## Add a machine

Open **Settings → Machines** and choose **Add machine**.

- **SSH target**: an alias from your SSH config or `user@host`, for example `admin@192.0.2.10`. Under **SSH options** you can set a port, an identity file and a jump host.
- **Wake-on-LAN**: the MAC address of the server's network card, for example `00:00:5E:00:53:01`. The broadcast address defaults to `255.255.255.255` and the port to 9; set the broadcast address of the server's network (such as `192.0.2.255`) if your router does not pass the default.
- **libvirt URI**: defaults to `qemu:///system`.
- **Virtual machines**: one entry per VM, with a name and its libvirt domain name (what `virsh list --all` shows). Choose **Windows guest** or **Linux guest** and enter the guest's address to let commands run inside it. Choose a **Screen access** to watch and drive its screen (see [A VM's screen](#a-vms-screen)).

Choose **Test connection** to check the SSH login, the server's status and libvirt before you save.

## Prepare the server

DevBench logs in without a password prompt, so the server needs:

1. **SSH key access.** Copy your public key to the server (`ssh-copy-id user@host`) and connect once from a terminal on the machine running the environment to accept the host key. DevBench never accepts host keys for you.
2. **libvirt without sudo.** Add your user to the `libvirt` group (`sudo usermod -aG libvirt $USER`, then log in again) and check that `virsh -c qemu:///system list --all` works over SSH.
3. **Wake-on-LAN**, if you want to wake it: turn it on in the server's firmware (BIOS/UEFI) and on its network card, for example with `sudo ethtool -s <interface> wol g` and a NetworkManager or systemd setting that keeps it after a reboot. The magic packet is sent from the machine running the environment, so that machine must be on the same network as the server.

## Windows and Linux guests

To run commands inside a VM, the guest needs its own SSH server and an address the server can reach:

- **Windows**: install and start OpenSSH Server (**Settings → System → Optional features**, then `Start-Service sshd` and `Set-Service sshd -StartupType Automatic`), and put your public key in the user's `.ssh\authorized_keys` (for administrators, `C:\ProgramData\ssh\administrators_authorized_keys`). Commands run in `cmd.exe`; wrap PowerShell as `powershell -NoProfile -Command "..."`.
- **Linux**: install `openssh-server` and add your key as on the server.

DevBench connects to the guest through the server (the server acts as the jump host), so the guest does not need to be reachable from your computer directly. Accept the guest's host key once from a terminal, for example `ssh -J user@host tester@192.0.2.20`.

Screenshots come from the VM's VNC display when it has one, and otherwise from libvirt (`virsh screenshot`), which needs no setup inside the guest.

## A VM's screen

DevBench shows a VM's screen live and passes on your mouse and keyboard over VNC. It connects through SSH to the server and from there to the display, so the display never has to be reachable from your network. Set it up in the VM's entry under **Screen access**:

- **QEMU display (libvirt)**: the VM's own screen, as QEMU shows it. It works from the firmware and the Windows login on, without anything installed in the guest. Give the domain a VNC display that listens on the server only, with a password of up to 8 characters, for example with `virsh edit win11`:

  ```xml
  <graphics type='vnc' port='-1' autoport='yes' listen='127.0.0.1' passwd='example1'>
    <listen type='address' address='127.0.0.1'/>
  </graphics>
  ```

  Shut the VM down and start it again, then check that `virsh domdisplay --type vnc win11` prints `vnc://127.0.0.1:0` or similar. DevBench asks libvirt for the port each time; set **Port** only if you want a fixed one. In virt-manager the same setting is **Display VNC** with the address **Localhost only**.

- **VNC server in the guest**: a VNC server running inside the VM, for example to see a guest's session at another resolution. Install one, set a password, and let it accept connections only from the server's address in its own settings and in the guest's firewall. DevBench connects to the guest's address on port 5900 unless you enter another host or port.

The **VNC password** is kept in DevBench's secret store, or read from a secret provider if you choose one, and never reaches the app. A saved password is dropped when you change where it is sent (the SSH target, the display's host, port or mode), so enter it again then. DevBench speaks VNC without encryption and with the classic VNC password, because the connection runs inside SSH; turn off TLS or VeNCrypt options on the VNC server.

To watch a VM, open **Machines** in the sidebar and choose the screen button next to a running VM. It opens as a tab beside the thread you have open, or over the page when no thread is open. In **Settings → Machines** the **⋮** menu has **Show the screen of** each VM with a display.

Anyone with the app open can watch. Choose **Take control** to use your mouse, wheel and keyboard in the VM, and **Release control** to hand it back. While you hold control, agents cannot click or type in that VM; they are told to wait. Control ends on its own a few seconds after you close the tab. The browser keeps some shortcuts for itself, so use **Ctrl+Alt+Del** in the toolbar for that combination.

## Status and quick actions

Once a machine is set up, the sidebar footer shows a **Machines** button. It lists each machine as **Online**, **Asleep** (does not answer and can be woken), **Offline** or **Connection failed**, with **Wake** while it sleeps, and each VM's state with **Start** or **Shut down**. Refresh to check every machine again.

## Agent access

Every machine has four switches under **Agent access**, all off by default:

| Switch                     | Lets agents                                                                                 |
| -------------------------- | ------------------------------------------------------------------------------------------- |
| **See it**                 | List it, read its status and its VMs' states, and take screenshots of its VMs.              |
| **Run commands**           | Run shell commands on the server and inside its VMs, as the SSH user you configured.        |
| **Power it on and off**    | Wake it and start its VMs. You approve every VM shutdown, reboot and force off in the app.  |
| **Use mouse and keyboard** | Click, drag, scroll, type and press keys on the screens of its VMs that have a VNC display. |

Agents get the machine tools (`machine_list`, `machine_status`, `machine_wake`, `machine_exec`, `vm_list`, `vm_action`, `vm_screenshot`, `vm_act`) in their next session once any machine allows anything. Each call is checked against that machine's switches when it runs, and appears in the thread's activity like any other tool call.

**Run commands** gives an agent a shell on the server with the SSH user's rights. Use a user without sudo, or one limited to what you want agents to do.

`vm_act` takes a list of actions and returns a screenshot afterwards when **See it** is also on. Its coordinates are pixels of the last screenshot the agent took of that VM, which DevBench scales back to the screen, so agents take a screenshot first. Open the VM's screen in the app to watch what an agent does, and take control to stop it.

**Use mouse and keyboard** lets an agent do whatever the logged-in user of that VM can do, and anything on the screen, including passwords and messages, ends up in the agent's conversation and with its provider. Give agents a VM, or a user account in it, that holds nothing you would not show them. Frames are not stored by DevBench.
