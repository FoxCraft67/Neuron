import type { Message } from "../index";

/** Namespace « extensions » — French (source of truth). */
const extensions = {
  // Section & headers
  title: "MCP & Skills",
  settingsDescription:
    "Serveurs MCP et skills globaux détectés sur Claude Code, Antigravity et Codex. Les valeurs secrètes (env et en-têtes) ne sont jamais affichées.",
  projectDescription:
    "Serveurs MCP et skills propres à ce projet, complétés par ceux hérités de ta configuration globale.",
  tabLabel: "MCP & Skills",
  tabMcp: "Serveurs MCP",
  tabSkills: "Skills",

  // Filters & actions
  allAgents: "Tous",
  searchPlaceholder: "Filtrer par nom, commande, URL, variable…",
  refresh: "Actualiser",
  openConfig: "Ouvrir le fichier",
  openFolder: "Ouvrir le dossier",
  preview: "Aperçu",
  copyCommand: "Copier la commande",
  copyUrl: "Copier l'URL",
  copied: "Copié",
  openFailed: "Impossible d'ouvrir cet emplacement",
  loadFailed: "Impossible de lire les MCP et skills",

  // Groups
  groupProject: "Définis dans ce projet",
  groupGlobal: "Hérités (global)",
  groupBuiltin: (v) => `Intégrés aux CLI (${v.n})`,
  locationsTitle: "Fichiers et dossiers inspectés",
  locationsDescription: "Emplacements lus sur cet appareil pour détecter les MCP et skills.",
  locationMissing: "Absent",
  locationKindMcp: "MCP",
  locationKindSkills: "Skills",

  // Scopes
  scopeProject: "Projet",
  scopeLocal: "Local (projet)",
  scopePlugin: "Plugin",
  scopeUser: "Utilisateur",
  scopeBuiltin: "Intégré",
  scopeNeuron: "Neuron",

  // Status & badges
  statusEnabled: "Actif",
  statusDisabled: "Désactivé",
  statusPending: "En attente d'approbation",
  managedByNeuron: "Géré par Neuron",
  managedByNeuronHint: "Injecté automatiquement par Neuron dans chaque session (mémoire, contexte projet, chats).",
  overriddenBy: "Surchargé par {scope}",
  sharedWith: "Partagé avec {agents}",
  envKeysTitle: "Variables d'environnement (noms uniquement, valeurs masquées)",
  headerKeysTitle: "En-têtes HTTP (noms uniquement, valeurs masquées)",
  pluginLabel: "Plugin : {name}",

  // Empty states
  emptyMcpGlobal: "Aucun serveur MCP configuré pour cet affichage.",
  emptyMcpProject: "Aucun serveur MCP défini directement dans ce projet.",
  emptySkillsGlobal: "Aucun skill utilisateur trouvé pour cet affichage.",
  emptySkillsProject: "Aucun skill défini directement dans ce projet.",
  emptySearch: "Aucun résultat pour « {query} ».",
  noDescription: "Aucune description.",

  // Skill preview dialog
  previewLoading: "Chargement du skill…",
  previewFailed: "Impossible de lire ce fichier de skill",
  previewRendered: "Rendu",
  previewRaw: "Brut",
  previewTruncated: "Fichier volumineux : aperçu tronqué aux premiers 256 Ko.",
  previewExtras: "Sous-dossiers inclus",
  previewEmpty: "Ce fichier est vide.",

  // Chat header popover (ExtensionsIndicator)
  indicatorButton: "MCP & Skills",
  indicatorTooltip: "Serveurs MCP et skills disponibles pour cet agent",
  indicatorAria: (v) => `MCP et skills (${v.mcp} MCP, ${v.skills} skills)`,
  indicatorTitle: "MCP & Skills actifs",
  indicatorSubtitle: "Disponibles pour {agent} dans ce chat",
  indicatorMcpHeading: (v) => `Serveurs MCP (${v.n})`,
  indicatorSkillsHeading: (v) => `Skills (${v.n})`,
  indicatorBuiltinNote: (v) =>
    Number(v.n) === 1 ? "+ 1 skill intégré au CLI" : `+ ${v.n} skills intégrés au CLI`,
  indicatorNoneMcp: "Aucun serveur MCP actif.",
  indicatorNoneSkills: "Aucun skill personnalisé.",
  indicatorOpenProject: "Voir dans le projet",
  indicatorOpenSettings: "Tous les MCP & Skills",
  indicatorRemoteNote: "Inspectés sur l'appareil hébergeant l'agent.",

  // Lot 2 — Management actions & badges
  addMcpButton: "Ajouter un MCP",
  createSkillButton: "Nouveau skill",
  checkHealth: "Vérifier",
  checkingHealth: "Vérification…",
  toggleEnable: "Activer {name}",
  toggleDisable: "Désactiver {name}",
  toggleFailed: "Impossible de changer l'état du serveur MCP",
  toggledEnabled: "Serveur MCP « {name} » activé",
  toggledDisabled: "Serveur MCP « {name} » désactivé",
  symlinkBadge: "Lien",
  symlinkHint: "Dossier installé par lien symbolique ou jonction",

  // Health check statuses
  healthOk: "OK",
  healthPending: "En attente",
  healthDisabled: "Désactivé",
  healthError: "Erreur",
  healthUnknown: "Inconnu",
  healthFailed: "Vérification impossible",

  // Add MCP dialog
  addMcpTitle: "Ajouter un serveur MCP",
  addMcpDescription: "Exécute la commande officielle du CLI choisi pour enregistrer le serveur.",
  addMcpAgent: "Agent",
  addMcpScope: "Portée",
  addMcpScopeUser: "Utilisateur (global)",
  addMcpScopeProject: "Projet (.mcp.json)",
  addMcpScopeLocal: "Local au projet (~/.claude.json)",
  addMcpScopeGlobalOnly: "{agent} enregistre les serveurs MCP en portée utilisateur globale.",
  addMcpName: "Nom du serveur",
  addMcpNamePlaceholder: "ex. github, postgres, linear",
  addMcpTransport: "Transport",
  addMcpTransportStdio: "Commande locale (stdio)",
  addMcpTransportHttp: "Serveur distant (HTTP)",
  addMcpTransportSse: "SSE (hérité)",
  addMcpCommand: "Commande",
  addMcpCommandPlaceholder: "ex. npx, uvx, node, python",
  addMcpArgs: "Arguments",
  addMcpArgsPlaceholder: "ex. -y @modelcontextprotocol/server-filesystem /chemin",
  addMcpArgsHint: "Séparés par des espaces ; utilise des guillemets pour les chemins contenant des espaces.",
  addMcpUrl: "URL du serveur",
  addMcpUrlPlaceholder: "https://mcp.exemple.com/mcp",
  addMcpBearerEnv: "Variable d'env pour le token Bearer (optionnel)",
  addMcpBearerEnvPlaceholder: "ex. LINEAR_API_KEY",
  addMcpEnvTitle: "Variables d'environnement",
  addMcpHeadersTitle: "En-têtes HTTP",
  addMcpAddPair: "Ajouter",
  addMcpKeyPlaceholder: "Nom",
  addMcpValuePlaceholder: "Valeur",
  addMcpHeaderKeyPlaceholder: "ex. Authorization",
  addMcpHeaderValuePlaceholder: "ex. Bearer …",
  addMcpShowSecret: "Afficher la valeur",
  addMcpHideSecret: "Masquer la valeur",
  addMcpSubmit: "Ajouter le serveur",
  addMcpAdding: "Ajout en cours…",
  addMcpSuccess: "Serveur MCP « {name} » ajouté",
  addMcpFailed: "Impossible d'ajouter le serveur MCP",

  // Remove MCP dialog
  removeMcpAria: "Supprimer {name}",
  removeMcpTitle: "Supprimer le serveur MCP « {name} » ?",
  removeMcpDescription: "Le serveur sera retiré de la configuration {agent} ({scope}) via son CLI officiel.",
  removeMcpConfirm: "Supprimer",
  removeMcpRemoving: "Suppression…",
  removeMcpSuccess: "Serveur MCP « {name} » supprimé",
  removeMcpFailed: "Impossible de supprimer le serveur MCP",

  // Create Skill dialog
  createSkillTitle: "Nouveau skill",
  createSkillDescription: "Crée un dossier contenant un fichier SKILL.md prêt à être découvert par les agents.",
  createSkillTarget: "Emplacement",
  createSkillTargetShared: "Partagé (.agents/skills)",
  createSkillScope: "Portée",
  createSkillDestination: "Destination",
  createSkillName: "Nom (identifiant)",
  createSkillNamePlaceholder: "ex. deploy-checklist, rust-review",
  createSkillDesc: "Description (quand l'activer)",
  createSkillDescPlaceholder: "Décris clairement ce que fait ce skill et dans quel cas l'agent doit l'utiliser.",
  createSkillBody: "Instructions Markdown",
  createSkillBodyPlaceholder: "# Mon skill\n\n## Étapes\n1. …",
  createSkillSubmit: "Créer le skill",
  createSkillCreating: "Création…",
  createSkillSuccess: "Skill « {name} » créé",
  createSkillFailed: "Impossible de créer le skill",

  // Delete Skill dialog
  deleteSkillAria: "Supprimer {name}",
  deleteSkillTitle: "Supprimer le skill « {name} » ?",
  deleteSkillTitleSymlink: "Retirer le lien du skill « {name} » ?",
  deleteSkillDescription: "Le dossier de ce skill et ses fichiers dans « {path} » seront définitivement supprimés.",
  deleteSkillDescriptionSymlink:
    "Ce skill est un lien symbolique / jonction : seul le raccourci dans « {path} » sera retiré, le dossier cible externe restera intact.",
  deleteSkillConfirm: "Supprimer",
  deleteSkillConfirmSymlink: "Retirer le lien",
  deleteSkillDeleting: "Suppression…",
  deleteSkillSuccess: "Skill « {name} » supprimé",
  deleteSkillFailed: "Impossible de supprimer le skill",
} satisfies Record<string, Message>;

export default extensions;
