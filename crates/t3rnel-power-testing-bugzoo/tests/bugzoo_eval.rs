use t3rnel_power_testing_bugzoo::{evaluate_bugzoo, BugZooMode};

#[tokio::test]
async fn bugzoo_defective_high_recall_and_clean_zero_false_positives() {
    let def_report = evaluate_bugzoo(BugZooMode::Defective).await.unwrap();
    assert_eq!(
        def_report.total_seeded,
        t3rnel_power_testing_bugzoo::bugzoo_answer_key().len()
    );
    assert!(
        def_report.recall >= 0.99,
        "missed seeded defects: {:?}",
        def_report.missed_check_ids
    );
    assert!(
        def_report.false_positive_check_ids.is_empty(),
        "unexpected false positives on defective target: {:?}",
        def_report.false_positive_check_ids
    );

    let clean_report = evaluate_bugzoo(BugZooMode::Clean).await.unwrap();
    assert_eq!(clean_report.total_seeded, 0);
    assert!(
        clean_report.false_positive_check_ids.is_empty(),
        "clean BugZoo triggered false positives: {:?}",
        clean_report.false_positive_check_ids
    );
    assert_eq!(clean_report.false_positive_rate, 0.0);
}
