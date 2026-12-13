# Signature slots and operator priorities for build 6913

Use with [B01 and B02](B.md) and the [fixture matrix](verification.md). The historical report maps one row to each slot in order. A slot in **Gaps** has a directly referenced observed graph with a missing operation after filtering. Every other slot still needs a fixture. **Ult** records errors from applying the legacy name heuristic to the raw ability key. A minus means a missed fourth slot and a plus means a false positive at that slot. Confirm the real event name and bound slot before changing behavior.

For each slot retain its original key, caster and ability handle, cast or passive trigger, recipient, effects, projectiles, world objects, sound and end conditions. Check interruptions, replacement and duplicate packets. Record unsupported stages and missing sources separately. Use the same key to join the full ability inventory. Never transfer evidence between abilities based solely on a shared resource.

## Main roster

| Rows | Hero | Slot 1 | Slot 2 | Slot 3 | Slot 4 | Gaps | Ult |
| --- | --- | --- | --- | --- | --- | --- | --- |
| hero-1…4 | Infernus | Napalm<br>`ability_incendiary_projectile` | Flame Dash<br>`ability_flame_dash` | Afterburn<br>`ability_afterburn` | Concussive Combustion<br>`ability_fire_bomb` | 2, 4 | +3, −4 |
| hero-5…8 | Seven | Lightning Ball<br>`citadel_ability_lightning_ball` | Static Charge<br>`citadel_ability_static_charge` | Power Surge<br>`ability_power_surge` | Storm Cloud<br>`citadel_ability_storm_cloud` | 2, 3, 4 | — |
| hero-9…12 | Vindicta | Stake<br>`citadel_ability_hornet_chain` | Flight<br>`citadel_ability_hornet_leap` | Crow Familiar<br>`citadel_ability_hornet_sting` | Assassinate<br>`citadel_ability_hornet_snipe` | 1, 2, 3, 4 | −4 |
| hero-13…16 | Lady Geist | Essence Bomb<br>`ability_blood_bomb` | Life Drain<br>`ability_life_drain` | Malice<br>`ability_blood_shards` | Soul Exchange<br>`ability_health_swap` | 4 | −4 |
| hero-17…20 | Abrams | Siphon Life<br>`citadel_ability_bull_heal` | Shoulder Charge<br>`citadel_ability_bull_charge` | Infernal Resilience<br>`citadel_ability_passive_beefy` | Seismic Impact<br>`citadel_ability_bull_leap` | 2, 4 | −4 |
| hero-21…24 | Wraith | Card Trick<br>`citadel_ability_card_toss` | Project Mind<br>`citadel_ability_projectmind` | Full Auto<br>`citadel_ability_wraith_rapidfire` | Telekinesis<br>`citadel_ability_psychic_lift` | 1, 3, 4 | −4 |
| hero-25…28 | McGinnis | Mini Turret<br>`citadel_ability_shieldedsentry` | Medicinal Specter<br>`citadel_ability_mobile_resupply` | Spectral Wall<br>`citadel_ability_fissure_wall` | Heavy Barrage<br>`citadel_ability_rocket_barrage` | 1, 2, 3, 4 | — |
| hero-29…32 | Paradox | Pulse Grenade<br>`citadel_ability_chrono_pulse_grenade` | Time Wall<br>`citadel_ability_chrono_time_wall` | Kinetic Carbine<br>`citadel_ability_chrono_kinetic_carbine` | Paradoxical Swap<br>`citadel_ability_chrono_swap` | 2, 3 | −4 |
| hero-33…36 | Dynamo | Kinetic Pulse<br>`citadel_ability_stomp` | Quantum Entanglement<br>`citadel_ability_void_sphere` | Rejuvenating Aurora<br>`citadel_ability_nikuman` | Singularity<br>`citadel_ability_self_vacuum` | 2, 3, 4 | −4 |
| hero-37…40 | Kelvin | Frost Grenade<br>`ability_ice_grenade` | Ice Path<br>`ability_icepath` | Arctic Beam<br>`ability_icebeam` | Frozen Shelter<br>`ability_ice_dome` | 3, 4 | −4 |
| hero-41…44 | Haze | Sleep Dagger<br>`ability_sleep_dagger` | Smoke Bomb<br>`ability_smoke_bomb` | Fixation<br>`ability_stacking_damage` | Bullet Dance<br>`ability_bullet_flurry` | 1, 2, 4 | — |
| hero-45…48 | Holliday | Powder Keg<br>`ability_explosive_barrel` | Bounce Pad<br>`ability_bounce_pad` | Crackshot<br>`ability_crackshot` | Spirit Lasso<br>`ability_gravity_lasso` | 1, 2, 3, 4 | — |
| hero-49…52 | Bebop | Exploding Uppercut<br>`citadel_ability_uppercut` | Sticky Bomb<br>`citadel_ability_sticky_bomb` | Grapple Arm<br>`citadel_ability_hook` | Hyper Beam<br>`citadel_ability_bebop_laser_beam` | 1, 2, 3, 4 | — |
| hero-53…56 | Calico | Gloom Bombs<br>`ability_nano_clustergrenade` | Leaping Slash<br>`ability_nano_dash` | Ava<br>`ability_nano_catform` | Return to Shadows<br>`ability_nano_shadow_pulse` | 2, 3, 4 | −4 |
| hero-57…60 | Grey Talon | Charged Shot<br>`ability_charged_shot` | Rain of Arrows<br>`ability_power_jump` | Spirit Snare<br>`ability_immobilize_trap` | Guided Owl<br>`ability_guided_arrow` | 1, 2, 3, 4 | — |
| hero-61…64 | Mo & Krill | Scorn<br>`ability_intimidate` | Burrow<br>`ability_burrow` | Sand Blast<br>`ability_throw_sand` | Combo<br>`ability_ult_combo` | 2, 3, 4 | — |
| hero-65…68 | Shiv | Serrated Knives<br>`citadel_ability_shiv_dagger` | Slice and Dice<br>`citadel_ability_shiv_dash` | Bloodletting<br>`citadel_ability_shiv_defer_damage` | Killing Blow<br>`citadel_ability_shiv_killing_blow` | 1, 2, 3, 4 | — |
| hero-69…72 | Ivy | Entangling Thorns<br>`citadel_ability_tengu_urn` | Kudzu Connection<br>`citadel_ability_tangotether` | Stone Form<br>`citadel_ability_tengu_stone_form` | Air Drop<br>`citadel_ability_tengu_airlift` | 2, 3, 4 | −4 |
| hero-73…76 | Warden | Alchemical Flask<br>`ability_warden_crowd_control` | Willpower<br>`ability_warden_high_alert` | Binding Word<br>`ability_warden_lock_down` | Last Stand<br>`ability_warden_riot_protocol` | 1, 2, 3, 4 | −4 |
| hero-77…80 | Yamato | Power Slash<br>`citadel_ability_power_slash` | Flying Slash<br>`citadel_ability_flying_strike` | Crimson Slash<br>`citadel_ability_healing_slash` | Shadow Transformation<br>`citadel_ability_infinity_slash` | 1, 2, 3, 4 | −4 |
| hero-81…84 | Lash | Ground Strike<br>`citadel_ability_lash_down_strike` | Grapple<br>`citadel_ability_lash` | Flog<br>`ability_lash_flog` | Death Slam<br>`citadel_ability_lash_ultimate` | 1, 2, 3, 4 | — |
| hero-85…88 | Viscous | Splatter<br>`viscous_goo_grenade` | The Cube<br>`viscous_restorative_goo` | Puddle Punch<br>`viscous_telepunch` | Goo Ball<br>`viscous_goo_bowling_ball` | 1, 3, 4 | −4 |
| hero-89…92 | Pocket | Barrage<br>`synth_barrage` | Flying Cloak<br>`synth_plasma_flux` | Enchanter's Satchel<br>`synth_pulse` | Affliction<br>`synth_affliction` | 1, 3, 4 | +1 |
| hero-93…96 | Mirage | Fire Scarabs<br>`mirage_fire_beetles` | Dust Devil<br>`mirage_tornado` | Djinn's Mark<br>`mirage_sand_phantom` | Traveler<br>`mirage_teleport` | 1, 2, 3, 4 | −4 |
| hero-97…100 | Vyper | Screwjab Dagger<br>`ability_viper_debuffdagger` | Lethal Venom<br>`ability_viper_venom` | Slither<br>`ability_viper_snakedash` | Petrifying Bola<br>`ability_viper_petrifybola` | 1, 4 | −4 |
| hero-101…104 | Sinclair | Vexing Bolt<br>`ability_magician_magicbolt` | Spectral Assistant<br>`ability_magician_cloneturret` | Rabbit Hex<br>`ability_magician_animalhexarea` | Audience Participation<br>`ability_magician_copyult` | 1, 2, 3, 4 | −4 |
| hero-105…108 | Mina | Rake<br>`ability_vampirebat_steallife` | Sanguine Retreat<br>`ability_vampirebat_batblink` | Love Bites<br>`ability_vampirebat_lovebites` | Nox Nostra<br>`ability_vampirebat_batswarm` | 1, 2, 4 | −4 |
| hero-109…112 | Drifter | Rend<br>`drifter_blood_blast` | Stalker's Mark<br>`drifter_shadow_mark` | Bloodscent<br>`ability_drifter_hunger` | Eternal Night<br>`drifter_darkness` | 1, 2, 3, 4 | — |
| hero-113…116 | Venator | Consecrating Grenade<br>`ability_priest_flashbang` | Gutshot<br>`ability_priest_knockback` | Hex-Lined Snap Trap<br>`ability_priest_beartrap` | Ira Domini<br>`ability_priest_weaponswap` | 1, 3, 4 | −4 |
| hero-117…120 | Victor | Pain Battery<br>`ability_frank_shocktarget2` | Jumpstart<br>`ability_frank_selfzap` | Aura of Suffering<br>`ability_frank_painaura` | Shocking Reanimation<br>`ability_frank_revive` | 1, 3, 4 | −4 |
| hero-121…124 | Paige | Bookwyrm<br>`ability_bookworm_dragonfire` | Plot Armor<br>`ability_bookworm_knightbarrier` | Captivating Read<br>`ability_bookworm_aoemagic` | Rallying Charge<br>`ability_bookworm_knightcharge` | 1, 2, 3, 4 | −4 |
| hero-125…128 | The Doorman | Call Bell<br>`ability_doorman_bomb` | Doorway<br>`ability_doorman_doorway` | Luggage Cart<br>`ability_doorman_luggage_cart` | Hotel Guest<br>`ability_doorman_hotel` | 1, 2, 3, 4 | −4 |
| hero-129…132 | Billy | Bashdown<br>`ability_punkgoat_ult` | Rising Ram<br>`ability_punkgoat_goatflip` | Blasted<br>`ability_punkgoat_blasted` | Chain Gang<br>`ability_punkgoat_tether` | 1, 2, 4 | +1, −4 |
| hero-133…136 | Graves | Jar of Dead<br>`ability_necro_hauntingskull` | Grasping Hands<br>`ability_necro_zombiewall` | Essence Theft<br>`ability_necro_fear` | Borrowed Decree<br>`ability_necro_gravestone` | 1, 2, 4 | −4 |
| hero-137…140 | Apollo | Disengaging Sigil<br>`ability_fencer_throwblade` | Riposte<br>`ability_fencer_riposte` | Flawless Advance<br>`ability_fencer_lunge` | Itani Lo Sahn<br>`ability_fencer_ultimate` | 1, 2, 3, 4 | — |
| hero-141…144 | Deadman Danny | Strix Salvo<br>`ability_deadpack_chargeblast` | Chimera Mk1<br>`ability_deadpack_rocketeer` | Jettison Fuel<br>`ability_deadpack_flamethrower` | Close The Deal<br>`ability_deadpack_ultimate` | 1, 2, 3, 4 | — |
| hero-145…148 | Rem | Pillow Toss<br>`ability_familiar_ability02` | Tag Along<br>`ability_familiar_attach` | Lil Helpers<br>`ability_familiar_helpinghands` | Naptime<br>`ability_familiar_ability01` | 1, 2, 3, 4 | −4 |
| hero-149…152 | Silver | Slam Fire<br>`ability_werewolf_unloadgun` | Boot Kick<br>`ability_werewolf_kickflip` | Entangling Bola<br>`ability_werewolf_netshot` | Lycan Curse<br>`ability_werewolf_transformation` | 1, 2, 3, 4 | −4 |
| hero-153…156 | Celeste | Light Eater<br>`ability_unicorn_radiantblast` | Dazzling Trick<br>`ability_unicorn_prismaticguard` | Radiant Daggers<br>`ability_unicorn_luminousstrike` | Shining Wonder<br>`ability_unicorn_dazzlingorb` | 1, 2, 3, 4 | −4 |
| hero-157…160 | Rat King | Scrap Grenade<br>`ability_ratking_scrap_grenade` | Rat Swarm<br>`ability_ratking_ratnibble` | Royal Pestments<br>`ability_ratking_ratarmor` | Rule, Ratannia!<br>`ability_ratking_standard_bearer` | 1, 2, 4 | −4 |
| hero-161…164 | Solomon | Setup Bishop<br>`ability_chessmaster_throwbishop` | Kingside Knight<br>`ability_chessmaster_knightbuff` | Rook Battery<br>`ability_chessmaster_forkpiece` | Develop Queen<br>`ability_chessmaster_queen` | 1, 4 | −4 |
| hero-165…168 | Nurse Harrow | Leech Therapy<br>`ability_nurse_leech_therapy` | Wretched Vapors<br>`ability_nurse_adrenaline_rush` | Healing Needles<br>`ability_nurse_healing_needles` | Lurking Terrors<br>`ability_nurse_fear` | 1 | −4 |

## Development roster

Keep these eight slots outside the main denominator. Confirm their build and availability for each recording.

| Rows | Hero | Slot 1 | Slot 2 | Slot 3 | Slot 4 | Gaps | Ult |
| --- | --- | --- | --- | --- | --- | --- | --- |
| development-1…4 | Violet | Living Ink<br>`ability_artist_homingbrush` | Flow State<br>`ability_artist_rollingprojectile` | Still Life<br>`ability_artist_tether` | Abstract Landscape<br>`ability_artist_bamboogrove` | n/a | n/a |
| development-5…8 | Baba | Threadsap<br>`ability_baba_bubbling_brew` | Granny Long Legs<br>`ability_baba_bench_run` | Baba's Brew<br>`ability_baba_hexing_brew` | Feed The Birds<br>`ability_baba_ultimate_2` | n/a | n/a |

## First operator combinations

For [D](D.md) and [F](F.md), use the observed row's full list of missing operations as a set. Skip empty sets and dedicated roots. Count a graph once when its last missing operation enters the cumulative set. The per-class counts overlap. A dependency match does not establish correct simulation or submitted draws.

| Task | Operation | Observed graphs using it | All graphs using it | Cumulative graphs with no remaining name gaps | Cumulative starts |
| --- | --- | --- | --- | --- | --- |
| D04 | `C_OP_SetCPOrientationToPointAtCP` | 41 | 269 | 8 | 293364 |
| D04 | `C_OP_SetPerChildControlPoint` | 39 | 358 | 11 | 381123 |
| D05 + F03 | `C_INIT_RandomSecondSequence` | 17 | 191 | 15 | 426772 |
| F02 | `C_OP_RenderOmni2Light` | 27 | 137 | 29 | 537944 |
| F02 | `C_OP_RenderStandardLight` | 223 | 1134 | 98 | 638476 |
| D06 | `C_OP_ConstrainDistance` | 68 | 526 | 104 | 644921 |

Recompute after every batch. Rank the remaining combinations by newly covered graphs and separately by starts. Keep at least one rare or unobserved class in each later pass. A missing CPU provider, material or camera input keeps the affected case open even when all class names match.
