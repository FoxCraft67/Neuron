import type { Message } from "../index";

/** Namespace « mobile » (app téléphone, mobile/) — French (source of truth). */
const mobile = {
  tabHome: "Accueil",
  tabChats: "Chats",
  tabDevices: "Ordinateurs",
  tabSettings: "Réglages",
  back: "Retour",
  newChat: "Nouveau chat",

  // Chats
  filterAll: "Tous",
  filterAttention: "À traiter",
  filterRunning: "En cours",
  noChats: "Aucun chat pour l'instant.",
  noChatsFiltered: "Rien ici.",
  noComputer: "Appairez d'abord un ordinateur où tourne Neuron.",
  pairComputer: "Appairer un ordinateur",
  pickProject: "Nouveau chat",
  noProject: "Sans projet",
  chatOn: "Chat sur {name}",
  chatOnHint: "Dossier par défaut de l'ordinateur",
  projects: "Projets",
  noProjects: "Aucun projet sur les ordinateurs connectés.",
  offline: "hors ligne",
  searchChats: "Rechercher un chat ou un projet",
  groupPinned: "Épinglés",
  groupToday: "Aujourd'hui",
  groupYesterday: "Hier",
  groupWeek: "7 derniers jours",
  groupOlder: "Plus ancien",

  // Accueil
  homeAttention: "À traiter",
  homeRunning: "En cours",
  homeRecent: "Récents",
  homeAllChats: "Tous les chats ({count})",
  homeCalm: "Rien ne vous attend : aucun agent ne travaille en ce moment.",

  // Ordinateurs
  computers: "Ordinateurs appairés",
  noComputers: "Aucun ordinateur appairé.",
  connected: "connecté",
  forget: "Oublier",
  forgetConfirm: "Ne plus piloter {name} depuis ce téléphone ?",
  addComputer: "Ajouter un ordinateur",
  addComputerHint:
    "Sur l'ordinateur : Paramètres → Appareils → Partager cet appareil → Afficher un code / QR code (ou `neuron remote code` sur un serveur), puis scanne le QR code.",
  scan: "Scanner le QR code",
  scanUnavailable: "Le scanner n'est disponible que sur le téléphone : collez l'invitation.",
  scanFailed: "Scan impossible",
  cameraDenied: "Accès à la caméra refusé",
  cameraDeniedHint: "Autorisez la caméra dans les réglages de l'application, ou collez l'invitation.",
  openAppSettings: "Réglages",
  invitePlaceholder: "neuron-pair:…",
  pairWithInvite: "Appairer",
  nearby: "Sur ce réseau",
  nearbyEmpty: "Aucun ordinateur visible sur ce réseau.",
  codePlaceholder: "Code à 6 chiffres",
  paired: "Appairé avec {name}",
  pairFailed: "Appairage impossible",

  // Réglages
  deviceName: "Nom de ce téléphone",
  deviceNameHint: "Affiché sur les ordinateurs appairés.",
  save: "Enregistrer",
  internet: "Hors du réseau local",
  internetHint: "Joindre les ordinateurs appairés depuis n'importe où (relais publics chiffrés de bout en bout).",
  notificationsHint:
    "Notifications : tant que l'app tourne, un chat qui attend votre accord, se termine ou échoue vous est signalé.",
  version: "Version {version}",
  updates: "Mises à jour",
  appearance: "Apparence",
  updateCheck: "Rechercher une mise à jour",
  updateAvailable: "Neuron {version} est disponible",
  updateInstall: "Mettre à jour",
  updateRetry: "Réessayer",
  updateInBrowser: "Télécharger dans le navigateur",
  updateDownloading: "Téléchargement de la mise à jour…",
  updateDownloadingPct: "Téléchargement… {pct} %",
  updateInstalling:
    "Android installe la mise à jour : Neuron va se fermer (une notification permet de le rouvrir), ou Android vous demande de confirmer.",
  updateInstallFailed: "Mise à jour impossible",
  updatePermissionTitle: "Autoriser Neuron à installer ses mises à jour",
  updatePermissionHint:
    "À faire une seule fois : activez « Autoriser cette source » pour Neuron, puis revenez ici, la mise à jour reprend toute seule.",
  updatePermissionAllow: "Ouvrir le réglage",
  updateUpToDate: "Vous avez la dernière version",
  updateDownloadFailed: "Impossible d'ouvrir le téléchargement",
} satisfies Record<string, Message>;

export default mobile;
