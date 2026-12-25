import type { Message } from "../index";

/** Namespace « settings » — French (source of truth). */
const settings = {
  // SettingsView
  title: "Paramètres",
  subtitle: "Préférences de Neuron, enregistrées automatiquement.",
  unavailable: "Paramètres indisponibles",

  // SettingsNav
  navLabel: "Sections des paramètres",
  navGeneral: "Général",
  navAgents: "Agents & CLI",
  navContext: "Chats & contexte",
  navDevices: "Appareils",
  navNotifications: "Notifications & raccourcis",
  navUpdates: "Mises à jour & tarifs",

  // SettingsSkeleton
  loadingLabel: "Chargement des paramètres",

  // useSettingsPatch
  saveFailed: "Impossible d'enregistrer les paramètres",

  // Shared by several sections
  inAppOnly: "Disponible dans l'application",
  test: "Tester",
  minUnit: "min",

  // LanguageCard
  language: "Langue",
  languageDescription: "Langue de l'interface de Neuron.",

  // AppearanceCard / ThemePicker
  theme: "Thème",
  themeDescription: "Habillage de l'interface, la disposition ne change pas.",
  themeDefault: "Par défaut",
  themeGlass: "Verre liquide",
  backdrop: "Fond",
  backdropDescription:
    "Ce qu'il y a derrière la fenêtre (flouté par Windows ou tel quel), ou ton image, que le verre déforme. Windows coupe son flou quand la fenêtre n'est pas active.",
  backdropDescriptionPainted: "Des lueurs colorées peintes par Neuron, ou ton image, que le verre déforme.",
  backdropWindow: "Flou Windows",
  backdropClear: "Transparent",
  backdropPainted: "Lueurs colorées",
  wallpaperCustom: "Ton image",
  wallpaperPick: "Choisir une image…",
  wallpaperChange: "Changer d'image…",
  wallpaperImportFailed: "Image non importée",

  // GeneralSection
  idleTitle: "Arrêt des agents inactifs",
  idleDescription:
    "Les processus inactifs sont arrêtés pour libérer la mémoire ; le chat reprend automatiquement au message suivant.",
  idleGroupLabel: "Délai avant arrêt des agents inactifs",
  idleNever: "Jamais",
  idlePreset: "{n} min",
  idleCustom: "Personnalisé",
  idleNeverHint: "Les agents restent actifs tant que Neuron est ouvert.",
  idleAfterPrefix: "Arrêt après",
  idleAfterSuffix: "min d'inactivité.",

  // PricingCard
  pricingUpdated: "Tarifs à jour",
  pricingModels: "{n} modèles",
  pricingFailed: "Mise à jour impossible",
  pricingTitle: "Tarifs des modèles",
  pricingDescription:
    "Codex et Antigravity ne communiquent que des tokens : le coût de chaque requête est estimé au tarif API public du modèle. Liste LiteLLM (tarifs officiels OpenAI, Anthropic, Google), téléchargée au plus une fois par jour ; un nouveau modèle est chiffré dès qu'il y apparaît.",
  pricingModelsUpdated: "modèles · mis à jour",
  pricingBuiltin: "Table intégrée (liste en ligne pas encore téléchargée)",
  pricingLastError: "Dernier essai : {error}",
  refresh: "Actualiser",

  // BackgroundSection
  keyShift: "Maj",
  keySpace: "Espace",
  shortcutAria: "Raccourci de la demande rapide",
  shortcutRecording: "Appuie sur la combinaison…",
  shortcutNeedModifier: "Ajoute Ctrl, Alt ou Win (ou une touche F1–F12).",
  bgTitle: "Arrière-plan",
  bgDescription:
    "Neuron reste dans la zone de notification (près de l'horloge) : les agents continuent, les notifications arrivent et la demande rapide reste disponible.",
  closeToTray: "Continuer en arrière-plan à la fermeture",
  closeToTrayDescription:
    "La croix cache la fenêtre au lieu de quitter. « Quitter Neuron » dans le menu de l'icône arrête tout.",
  launchWithWindows: "Lancer avec Windows",
  launchAtLogin: "Lancer à l'ouverture de session",
  launchDescriptionDev:
    "Démarre Neuron discrètement dans la zone de notification à l'ouverture de session (sans effet en mode dev : seule l'app installée s'inscrit au démarrage).",
  launchDescription: "Démarre Neuron discrètement dans la zone de notification à l'ouverture de session.",
  quickTitle: "Demande rapide",
  quickDescription:
    "Depuis n'importe quelle app (même en jeu, en plein écran fenêtré), un raccourci ouvre une petite fenêtre pour écrire ta demande et l'envoyer à un nouveau chat ou à un chat récent.",
  quickEnable: "Activer la demande rapide",
  quickShortcut: "Raccourci global",
  quickShortcutLinux:
    "Clique puis appuie sur la combinaison. Sous Wayland, les raccourcis globaux n'existent pas : lie la commande « neuron --quick » à un raccourci de ton bureau (Hyprland, KDE, GNOME…).",
  quickShortcutHint: "Clique puis appuie sur la combinaison (avec Ctrl, Alt ou Win). Échap pour annuler.",
  shortcutReset: "Raccourci par défaut",
  shortcutDefault: "Par défaut : {shortcut}",

  // NotificationsSection
  notifTitle: "Notifications",
  notifDescription: "Uniquement quand la fenêtre Neuron n'est pas au premier plan.",
  notifEnable: "Activer les notifications",
  notifEnableDescription: "Alertes système pour suivre l'activité des agents en arrière-plan",
  notifBlocked: "Notifications bloquées",
  notifBlockedWindows:
    "Windows a bloqué les notifications de Neuron. Autorise-les dans Paramètres Windows › Système › Notifications.",
  notifBlockedOther:
    "Le système a bloqué les notifications de Neuron. Autorise-les dans les réglages de notifications de ton bureau.",
  notifPermission: "Demande d'autorisation",
  notifPermissionDescription: "Un agent attend ton accord pour utiliser un outil",
  notifFinished: "Fin de réponse",
  notifFinishedDescription: "Un agent a terminé sa réponse",
  notifErrorDescription: "Un chat s'est arrêté sur une erreur",
  notifRemoteDevices: "Autres appareils",
  notifRemoteDevicesDescription: "Alerter aussi pour les chats lancés sur les autres appareils connectés",
  notifTestBody: "Les notifications fonctionnent.",
  notifSent: "Notification envoyée",

  // ContextSection
  contextTitle: "Contexte injecté",
  contextDescription: "Éléments transmis automatiquement au démarrage d'un nouveau chat.",
  ctxMemory: "Mémoire globale",
  ctxMemoryDescription: "Tes préférences et règles enregistrées dans memory.md",
  ctxGit: "Instantané git",
  ctxGitDescription: "Branche, statut et derniers commits du projet",
  ctxRecent: "Fichiers récents",
  ctxRecentDescription: "Fichiers du projet modifiés récemment",
  ctxNewChatsOnly: "S'applique aux nouveaux chats uniquement : le contexte est figé à la création du chat.",
  openMemory: "Ouvrir la mémoire",

  // ShortcutsSection
  shortcutsTitle: "Raccourcis clavier",
  shortcutsDescription: "Ctrl correspond à ⌘ sur macOS.",

  // AgentsMcpCard
  toolMemory: "Lit, cherche, enregistre, corrige ou retire des souvenirs.",
  toolContext: "Lit ou met à jour le .neuron/context.md du projet du chat.",
  toolChats: "Lister, lire et chercher dans tes autres chats.",
  toolChatsSend: "Envoyer un message à un autre chat, en démarrer un nouveau et attendre sa réponse.",
  copyCommandFailed: "Impossible de copier la commande",
  mcpTitle: "Agents & MCP",
  mcpDescription:
    "Les agents lisent et enrichissent la mémoire en direct via le serveur MCP de Neuron (état par agent dans « Fournisseurs IA »).",
  mcpDisabled: "Serveur MCP désactivé",
  mcpTools: "Outils exposés",
  mcpServerCommand: "Commande du serveur",
  copyCommand: "Copier la commande",

  // InterChatCard
  interChatTitle: "Entre chats",
  interChatDescription:
    "Contrôle si un agent peut consulter tes autres chats, leur envoyer un message ou démarrer un nouveau chat.",
  interChatModeLabel: "Accès aux autres chats",
  interChatModeDescription:
    "En mode « Lecture et envoi », Claude Code et Antigravity demandent ton accord à chaque envoi.",
  interChatModeOff: "Désactivé",
  interChatModeRead: "Lecture seule",
  interChatModeSend: "Lecture et envoi",
  interChatScopeLabel: "Chats visibles",
  interChatScopeDescription: "Limite quels chats un agent peut lister, lire ou contacter.",
  interChatScopeAll: "Tous les chats",
  interChatScopeProject: "Le projet de l'agent seulement",
  interChatAutoSendCli: "Codex peut envoyer sans demander",
  interChatAutoSendCliDesc: "Exposer l'outil d'envoi aux agents qui n'ont pas de carte d'approbation dans Neuron.",
  interChatAutoSendCliWarning:
    "Attention : Codex ne demande pas de confirmation avant d'envoyer un message ou de démarrer un autre chat.",
  interChatRestartNote: "Les changements s'appliquent aux nouveaux chats ou aux chats redémarrés.",
  interChatDevicesNote:
    "Les agents atteignent aussi les chats des appareils que cet ordinateur pilote (Appareils), selon le niveau d'accès que chacun t'a accordé : lecture pour lire et attendre, chat pour écrire.",

  // GroupChatCard
  groupChatTitle: "Chats de groupe",
  groupChatDescription: "Plusieurs IA dans une même conversation : elles se répondent et se répartissent le travail.",
  groupTurnsLabel: "Autonomie des IA",
  groupTurnsDescription:
    "Tours que chaque IA peut enchaîner après ton message avant de t'attendre. Sans limite : elles travaillent jusqu'à avoir fini, ou jusqu'à ce que tu les arrêtes. S'applique aux nouveaux groupes.",

  // AgyMemoryLine
  agyConnected: "Antigravity connecté à la mémoire",
  agyDisconnected: "Antigravity déconnecté de la mémoire",
  agyConnectFailed: "Impossible de connecter Antigravity",
  agyDisconnectFailed: "Impossible de déconnecter Antigravity",
  memoryLinked: "Mémoire Neuron branchée",
  unplug: "Débrancher",
  memoryOutdated: "Mémoire à rebrancher (chemin de Neuron changé)",
  agyMcpHint:
    "Antigravity n'accepte pas de serveur MCP par session : Neuron l'inscrit une fois dans sa configuration (agy mcp add neuron).",
  agyLegacyGlobalHint:
    "Neuron injecte désormais sa mémoire par session via ACP : tu peux retirer l'ancienne inscription globale pour éviter les outils en double.",
  agyRemoveLegacyMcp: "Retirer l'ancienne config globale",
  memoryNotLinked: "Mémoire Neuron non branchée",
  replug: "Rebrancher",
  plugMemory: "Brancher la mémoire",

  // ProvidersCard
  providersTitle: "Fournisseurs IA",
  providersDescription:
    "Les CLI que Neuron pilote. L'installation, la connexion et les mises à jour s'ouvrent dans un terminal ; Neuron détecte la fin tout seul.",
  recheck: "Vérifier à nouveau",
  unknownState: "État inconnu",
  ready: "Prêt",
  memoryEverySession: "Mémoire Neuron branchée à chaque session",
  officialCommand: "Commande officielle : ",
  commandLabel: "Commande : ",
  notInstalled: "Non installé",
  installedNotSignedIn: "Installé · non connecté",
  installedUnverifiable: "Installé · connexion non vérifiable",
  signedIn: "Connecté",
  signedInAs: "Connecté · {account}",
  cliUpdateAvailable: "Mise à jour disponible : {version}",
  cliUpToDate: "À jour ({version})",
  cliLatestUnknown: "Dernière version inconnue",
  cliUpdateAction: "Mettre à jour",
  cliUpdating: "Mise à jour…",
  cliUpdateFailed: "La mise à jour de {agent} a échoué",
  cliAlreadyUpToDate: "{agent} est déjà à jour",
  cliUpdated: "{agent} mis à jour ({version})",
  cliUpdatesCheck: "Vérifier",
  cliUpdatesCheckFailed: "Impossible de vérifier les mises à jour des CLI",
  cliUpdatesCheckedAt: "Mises à jour des CLI vérifiées {when}",
  cliUpdatesNeverChecked: "Mises à jour des CLI jamais vérifiées",
  cliUpdateAvailableTitle: "Mise à jour de {agent} disponible",
  cliUpdateAvailableBody: "{from} → {to} · Paramètres → Agents & CLI",
  cliUpdateSee: "Voir",

  // GenericClisSection
  cliDeleted: "CLI supprimé",
  cliDeleteFailed: "Impossible de supprimer le CLI",
  genericTitle: "CLI génériques",
  genericDescription:
    "Un processus par message, sans mémoire entre les messages ni demande d'autorisation. Utilisable comme modèle dans « Nouveau chat ».",
  addCli: "Ajouter un CLI",
  genericEmpty: "Aucun CLI générique. Ajoute Ollama, Aider, Gemini CLI… pour les utiliser comme modèle.",

  // GenericCliEditor
  cliSaved: "CLI enregistré",
  cliSaveFailed: "Impossible d'enregistrer le CLI",
  editCli: "Modifier « {name} »",
  newCli: "Nouveau CLI",
  presets: "Préréglages",
  cliName: "Nom",
  cliCommand: "Commande",
  cliArgs: "Arguments",
  cliArgsHint: "(un par ligne)",
  promptReplaced: "sera remplacé par ton message ; sans",
  promptStdin: ", le message est envoyé sur l'entrée standard.",
  pty: "Pseudo-terminal",
  ptyDescription: "Pour les outils qui exigent un vrai terminal ; les codes couleur sont retirés.",
  preview: "Aperçu",

  // GenericCliCommandPreview
  commandPlaceholder: "commande…",
  stdinHint: "← message sur stdin",

  // GenericCliDeleteDialog
  deleteCliTitle: "Supprimer ce CLI ?",
  deleteCliDescription: "Les chats existants qui l'utilisent ne pourront plus envoyer de message.",

  // GenericCliTestResult
  testReceivedIn: "Réponse reçue en",
  testFailed: "Échec du test",
  closeTestResult: "Fermer le résultat du test",
  noOutput: "(aucune sortie)",

  // AgentAccessButton
  installing: "Installation en cours…",
  signingIn: "Connexion en cours…",
  stopWaiting: "Arrêter d'attendre",
  installAgent: "Installer {agent}",
  signInAgent: "Se connecter à {agent}",
  install: "Installer",
  signIn: "Se connecter",

  // stores/access
  installFailed: "Installation impossible",
  signInFailed: "Connexion impossible",
  agentInstalled: "{agent} est installé",
  signInRemaining: "Il reste à te connecter à ton compte.",
  agentSignedIn: "{agent} est connecté",

  // DevicesSection
  devicesUnavailable: "Appareils indisponibles",
  devicesUpdateFailed: "Modification impossible",
  devicesThisDeviceTitle: "Cet appareil",
  devicesNetworkDetails: "Détails réseau",
  devicesAccessTitle: "Partager cet appareil",
  devicesAllowControl: "Autoriser d'autres appareils à piloter celui-ci",
  devicesAllowControlLocalDesc:
    "Les appareils appairés accèdent à tes chats selon le niveau choisi. Réseau local uniquement.",
  devicesAllowControlInternetDesc:
    "Les appareils appairés accèdent à tes chats selon le niveau choisi, sur le réseau local ou à distance.",
  devicesAllowControlDescription:
    "Les appareils appairés accèdent à tes chats selon le niveau choisi.",
  devicesAllowInternet: "Accessible hors du réseau local",
  devicesAllowInternetDescription:
    "Pilote tes appareils et laisse-les joindre celui-ci depuis n'importe où (4G, autre Wi-Fi). Connexion chiffrée de bout en bout, directe ou via relais public.",
  devicesNameLabel: "Nom de cet appareil",
  devicesNameDescription: "Affiché aux autres appareils lors de l'appairage et dans la barre latérale.",
  devicesNamePlaceholder: "Mon ordinateur",
  devicesIdLabel: "Identifiant de cet appareil",
  devicesPortLabel: "Port réseau local (UDP)",
  devicesPortHint: "À autoriser dans le pare-feu sous Linux (ex. ufw allow {port}/udp).",
  devicesPairTitle: "Appairer un appareil",
  devicesPairDescription:
    "Choisis le niveau d'accès puis génère un code temporaire (2 minutes) ou un QR code pour autoriser un autre appareil.",
  devicesPairLevelLabel: "Niveau d'accès accordé",
  devicesPairAction: "Afficher un code / QR code",
  devicesPairCancelFailed: "Impossible d'annuler l'appairage",
  devicesPairInstructions:
    "Sur l'autre ordinateur : Paramètres → Appareils → Connecter un ordinateur, puis saisis ce code.",
  devicesPairDesktopCol: "Autre ordinateur",
  devicesPairPhoneCol: "Téléphone (QR code)",
  devicesPairGrantedLevel: "Niveau : {level}",
  devicesCodeExpiresIn: "Expire dans {time}",
  devicesPairedClient: "{name} peut maintenant piloter cet appareil",
  devicesClientsTitle: "Appareils autorisés",
  devicesClientsDescription: "Choisis ce que chaque appareil appairé peut faire ici.",
  devicesClientsEmpty: "Aucun appareil ne pilote celui-ci.",
  devicesConnected: "Connecté",
  devicesLastSeen: "Vu {time}",
  devicesNeverConnected: "Jamais connecté",
  devicesPathDirect: "Directe",
  devicesPathRelay: "Via relais",
  devicesLevelAria: "Niveau d'accès pour {name}",
  devicesLevelRead: "Lecture",
  devicesLevelReadDesc: "Voit les chats et l'accueil",
  devicesLevelChat: "Chat",
  devicesLevelChatDesc: "Écrit, arrête, approuve",
  devicesLevelFull: "Complet",
  devicesLevelFullDesc: "Tout, y compris Tout autoriser et les projets",
  devicesLevelFailed: "Impossible de modifier le niveau d'accès",
  devicesRevokeTitle: "Retirer cet appareil ?",
  devicesRevokeDescription: "{name} ne pourra plus piloter cet appareil.",
  devicesHostsTitle: "Ordinateurs que je pilote",
  devicesHostsDescription: "Les chats et projets des ordinateurs connectés apparaissent directement dans Neuron.",
  devicesHostsEmpty: "Aucun ordinateur connecté. Connecte-en un pour voir et piloter ses chats ici.",
  devicesAddAction: "Connecter un ordinateur",
  devicesForget: "Oublier",
  devicesForgetTitle: "Oublier cet appareil ?",
  devicesForgetDescription: "Tu ne piloteras plus {name} et ses chats n'apparaîtront plus ici.",
  devicesAddDialogTitle: "Connecter un ordinateur",
  devicesAddDialogDescription: "Connecte un autre ordinateur Neuron sur ton réseau local ou à distance.",
  devicesAddTabLocal: "Réseau local",
  devicesAddTabRemote: "À distance (invitation)",
  devicesScanning: "Recherche d'ordinateurs sur le réseau local…",
  devicesScanHelpTitle: "Aucun ordinateur trouvé ?",
  devicesScanHelpBody:
    "Vérifie que les deux machines sont sur le même réseau, que « Partager cet appareil » est activé sur l'autre PC, et que le pare-feu autorise le port UDP.",
  devicesAddHint: "L'autre ordinateur doit avoir activé « Partager cet appareil ».",
  devicesEnterCode: "Code affiché sur {name}",
  devicesEnterCodeHint:
    "Saisis le code à 6 chiffres affiché dans Paramètres → Appareils sur l'autre ordinateur.",
  devicesPairSubmit: "Connecter",
  devicesPairedHost: "{name} est connecté : ses chats apparaissent dans la barre latérale.",
  devicesInviteLabel: "Lien d'invitation (hors réseau local)",
  devicesPhoneQrLabel: "Scanne ce QR code depuis l'app mobile Neuron.",
  devicesInviteQrAlt: "QR code de l'invitation d'appairage",
  devicesInviteHint:
    "Hors réseau local : Connecter un ordinateur → À distance (invitation), puis colle ce lien.",
  devicesInviteTitle: "Connecter avec une invitation",
  devicesInviteDescription:
    "Ordinateur hors de ton réseau (serveur, VPS) : colle l'invitation affichée par « neuron remote code » ou dans Paramètres → Appareils.",
  devicesInvitePlaceholder: "neuron-pair:…",
  devicesInviteNeedsInternet: "Active d'abord « Accessible hors du réseau local » sur cet appareil.",
  devicesInviteEnableInternet: "Activer",
  devicesAllowTools: "Autoriser les outils distants",
  devicesAllowToolsDescription:
    "Permet aux appareils appairés (niveau Complet) d'utiliser leur IA pour lire/modifier des fichiers sur cet appareil.",
  devicesAllowShell: "Autoriser les commandes shell",
  devicesAllowShellDescription:
    "Permet aussi d'exécuter des commandes terminal à distance (PowerShell/sh). Laisse désactivé si tu n'as besoin que de lire et éditer des fichiers.",
  devicesAllowShellWarning:
    "Attention : les commandes shell ne sont pas confinées au dossier du projet (contrairement à la lecture/édition de fichiers).",
  devicesToolsScopeLabel: "Dossiers accessibles aux outils distants",
  devicesToolsScopeProjects: "Projets Neuron uniquement",
  devicesToolsScopeProjectsDesc: "Confiné aux dossiers des projets enregistrés sur cet appareil",
  devicesToolsScopeFull: "Tout le disque",
  devicesToolsScopeFullDesc: "N'importe quel dossier accessible par ta session",
  devicesToolsNote:
    "Conçu pour piloter tes propres appareils entre eux. Tu restes responsable du respect des conditions d'utilisation de tes fournisseurs IA.",
  devicesGrantsTitle: "Accès dossier temporaires",
  devicesGrantsDescription: "Dossiers de cet appareil actuellement accessibles par l'IA d'un autre appareil (expiration glissante 24 h).",
  devicesGrantsEmpty: "Aucun accès temporaire actif.",
  devicesGrantRevoke: "Révoquer",
  devicesGrantRevoked: "Accès révoqué",
  devicesGrantRevokeFailed: "Impossible de révoquer l'accès",
  devicesGrantReadOnly: "Lecture seule",
  devicesGrantExpiresIn: "Expire dans {time}",
  devicesGrantOpenChat: "Ouvrir le chat",
  devicesHostToolsReady: "Outils distants actifs",
  devicesHostToolsTooltipFiles: "Lecture/édition de fichiers à distance activée sur cet ordinateur (shell désactivé).",
  devicesHostToolsTooltipShell: "Lecture/édition de fichiers et commandes shell à distance activées sur cet ordinateur.",
  updatesTitle: "Mises à jour",
  updatesDescription: "Nouvelles versions de Neuron publiées sur GitHub.",
  updatesNeverChecked: "Pas encore vérifié",
  updatesUpToDate: "Neuron {version} est à jour",
  updatesAvailableTitle: "Neuron {version} est disponible",
  updatesAvailableBody: "Installe-la depuis Paramètres → Mises à jour & tarifs.",
  updatesInstalled: "Installée : {version}",
  updatesCheckedAgo: "vérifié {time}",
  updatesCheck: "Vérifier",
  updatesInstall: "Installer {version}",
  updatesDownloading: "Téléchargement… {percent}",
  updatesInstallingStep: "Installation…",
  updatesSucceededToast: "Neuron est à jour (v{version})",
  updatesFailedToast: "La mise à jour vers v{version} n'a pas abouti",
  updatesHowWindows:
    "Neuron se ferme, accepte l'autorisation Windows, la mise à jour s'installe en arrière-plan et Neuron redémarre tout seul.",
  updatesHowLinuxInApp:
    "Neuron télécharge la nouvelle version, l'installe (mot de passe administrateur demandé) puis redémarre tout seul. Les chats en cours sont interrompus.",
  updatesHowLinux:
    "La mise à jour s'exécute dans un terminal (install.sh) : Neuron se ferme le temps de l'installer (quelques secondes), relance-le ensuite.",
  updatesAuto: "Vérifier automatiquement",
  updatesAutoDescription: "Au démarrage puis toutes les 12 h ; une notification par nouvelle version.",
  webkitBugTitle: "WebKitGTK {version} : crash connu au collage",
  webkitBugBody:
    "Cette version du moteur d'affichage fait planter Neuron quand on colle avec un presse-papiers vide (corrigé en 2.54.2). En attendant, Neuron lit le presse-papiers lui-même. Mets le système à jour, puis redémarre Neuron :",
  webkitBugToast: "Mets le système à jour (WebKitGTK 2.54.2 ou plus récent), puis redémarre Neuron.",
  crashToastTitle: "Neuron s'est fermé de façon inattendue",
  crashToastBody: "La session lancée {time} ne s'est pas terminée normalement. Son journal est dans le dossier logs.",
  crashToastWebkit: "Cause probable : le bug de WebKitGTK {version} au collage. Mets le système à jour.",
} satisfies Record<string, Message>;

export default settings;
